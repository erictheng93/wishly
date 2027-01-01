// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import Bell from '../app/components/creator/Bell.vue'
import Notifications from '../app/pages/me/notifications.vue'
import { useInbox } from '../app/composables/useInbox'
import { pickToast } from '../app/utils/inboxStream'
import { mount } from './vueHarness'

const api = vi.fn(), navigateTo = vi.fn()
let store: Map<string, any>
let mounted: ReturnType<typeof mount>[] = []
const stubs = Object.fromEntries(['NuxtLink', 'UiIcon', 'CreatorHeader'].map(n => [n, { render: () => null }]))
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v?: any) => void, reject!: (e: Error) => void; const promise = new Promise<any>((a, b) => { resolve = a; reject = b }); return { promise, resolve, reject } }
const row = (id: string) => ({ id, title: id, link: `/x/${id}`, read_at: null as string | null, created_at: '2027-01-01T00:00:00Z' })
const list = (unread: number, ...items: any[]) => ({ items, unread, next_cursor: null })
// 每個 GET / POST 都是一個可控的 promise
let gets: ReturnType<typeof deferred>[], posts: ReturnType<typeof deferred>[]

beforeEach(() => {
  store = new Map(); gets = []; posts = []
  api.mockImplementation((_: string, o?: any) => { const d = deferred(); (o?.method === 'POST' ? posts : gets).push(d); return d.promise })
  for (const [k, v] of Object.entries({
    computed, onBeforeUnmount, onMounted, ref, useId, watch, useInbox, pickToast, navigateTo,
    useState: (k: string, init: () => any) => { if (!store.has(k)) store.set(k, ref(init())); return store.get(k) },
    useApi: () => ({ api }), useAuth: () => ({ user: ref({ id: 'u' }) }), useI18n: () => ({ t: (k: string) => k }),
    useRoute: () => ({ query: {}, fullPath: '/' }), useRouter: () => ({}), useHead: () => {}, definePageMeta: () => {},
    errMsg: (e: any) => e.message, intlLocale: () => 'zh-TW',
  })) vi.stubGlobal(k, v)
})
afterEach(async () => {
  mounted.forEach(m => m.unmount()); mounted = []
  posts.forEach(p => p.resolve()); await settle() // 不把進行中的寫入留給下一個測試
  vi.unstubAllGlobals(); api.mockReset(); navigateTo.mockReset()
})

async function loaded() {
  const inbox = useInbox()
  const p = inbox.refresh(); await settle()
  gets[0]!.resolve(list(5, row('a'), row('b'))); await p
  return inbox
}

it('單則已讀：回應前就扣一次，連點不重複扣，失敗還原', async () => {
  const inbox = await loaded()
  const n = inbox.latest.value[0]
  void inbox.readOne(n); void inbox.readOne(n)
  expect([inbox.unread.value, !!n.read_at, posts.length]).toEqual([4, true, 1])
  posts[0]!.reject(new Error('boom')); await settle()
  expect([inbox.unread.value, inbox.latest.value[0].read_at]).toEqual([5, null])
})

it('寫入前或途中發出的 GET 不蓋掉已讀，寫完只重抓一次', async () => {
  const inbox = await loaded()
  const p = inbox.refresh(); await settle() // 途中
  void inbox.readOne(inbox.latest.value[0])
  gets[1]!.resolve(list(5, row('a'), row('b'))); await settle()
  expect([inbox.unread.value, gets.length]).toEqual([4, 2]) // 丟棄，寫入完成前不重抓
  void inbox.refresh() // SSE 訊號
  posts[0]!.resolve(); await settle()
  expect(gets).toHaveLength(3)
  gets[2]!.resolve(list(4, { ...row('a'), read_at: 'x' }, row('b'))); await settle()
  gets[3]?.resolve(list(4, { ...row('a'), read_at: 'x' }, row('b'))); await p; await settle()
  expect(inbox.unread.value).toBe(4)
  expect(gets.length).toBeLessThanOrEqual(4) // 途中的 SSE 訊號最多再補一次
  expect(inbox.toast.value).toBeNull()
})

it('鈴鐺：不等回應就導頁；全部已讀失敗在面板內顯示並只還原這次改到的', async () => {
  const inbox = await loaded()
  inbox.latest.value[1].read_at = 'earlier'
  mounted.push(mount(Bell, {}, stubs))
  const click = async (s: string) => { mounted[0]!.el.querySelector<HTMLElement>(s)!.click(); await settle() }
  await click('.c-bell-btn'); await click('footer button')
  expect([inbox.unread.value, !!inbox.latest.value[0].read_at]).toEqual([0, true])
  posts[0]!.reject(new Error('boom')); await settle()
  expect([inbox.unread.value, inbox.latest.value[0].read_at, inbox.latest.value[1].read_at]).toEqual([5, null, 'earlier'])
  expect(mounted[0]!.el.querySelector('[role="alert"]')!.textContent).toBe('boom')
  await click('li button')
  expect(navigateTo).toHaveBeenCalledWith('/x/a')
})

it('通知頁：超過 20 筆時鈴鐺已讀會反映；全部已讀的錯誤不被背景重抓清掉', async () => {
  const inbox = useInbox()
  mounted.push(mount(Notifications, {}, stubs))
  await settle()
  const rows = Array.from({ length: 21 }, (_, i) => row(`n${i}`))
  gets[0]!.resolve(list(21, ...rows)); await settle()
  void inbox.readOne(row('n0')); await settle()
  expect(mounted[0]!.el.querySelectorAll('li.unread')).toHaveLength(20)
  posts[0]!.resolve(); await settle()
  inbox.items.value = inbox.items.value.slice(0, 2)
  await settle()
  const all = [...mounted[0]!.el.querySelectorAll('button')].find(b => b.textContent === 'me.notifications.readAll' || b.textContent === '全部標為已讀')!
  all.click(); await settle()
  posts[1]!.reject(new Error('boom')); await settle()
  inbox.version.value++; await settle() // 失敗後的背景重抓
  expect(mounted[0]!.el.querySelector('[role="alert"]')?.textContent).toBe('boom')
})
