// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, h, nextTick, onBeforeUnmount, onMounted, ref, Suspense, watch } from 'vue'
import Friends from '../app/pages/friends.vue'
import Profile from '../app/pages/u/[handle].vue'
import { useFriendRequests } from '../app/composables/useFriendRequests'
import { mount } from './vueHarness'

const api = vi.fn()
const $fetch = vi.fn()
const states = new Map<string, any>()
let mounted: ReturnType<typeof mount> | undefined
const stubs = Object.fromEntries(['NuxtLink', 'UiIcon', 'ClientOnly', 'CreatorHeader', 'CreatorSheet', 'CreatorConfirm', 'CreatorQr', 'CreatorProfileSections', 'GuestCatalogGrid'].map(n => [n, { render: () => null }]))
stubs.ClientOnly = { render(this: any) { return this.$slots.default?.() } } as any
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v?: any) => void, reject!: (e: Error) => void; const promise = new Promise<any>((a, b) => { resolve = a; reject = b }); return { promise, resolve, reject } }
const show = async (c: any) => { mounted = mount({ render: () => h(Suspense, null, { default: () => h(c) }) }, {}, stubs, { profilePath: () => '/u/x' }); await settle() }
const button = (text: string) => [...mounted!.el.querySelectorAll('button')].find(b => b.textContent!.trim() === text)
const click = async (text: string) => { button(text)!.click(); await settle() }

beforeEach(() => {
  states.clear()
  for (const [k, v] of Object.entries({
    computed, nextTick, onBeforeUnmount, onMounted, ref, watch, $fetch,
    definePageMeta: () => {}, useHead: () => {}, useSeoMeta: () => {}, useRoute: () => ({ params: { handle: 'bob' }, fullPath: '/u/bob' }),
    useState: (k: string, init: () => any) => { if (!states.has(k)) states.set(k, ref(init())); return states.get(k) },
    useApi: () => ({ api, base: '' }), useAuth: () => ({ user: ref({ id: 'me' }), fetchMe: async () => {} }), useFriendRequests,
    useCloseFriends: () => ({ ids: ref(new Set()), load: async () => {}, toggle: async () => {} }),
    useRuntimeConfig: () => ({ public: {} }), useRequestURL: () => new URL('http://x'), useFetch: async () => ({ data: ref(null) }),
    apiErrMsg: (e: any) => e.message, nativeHeaders: () => ({}), localDay: () => '2027-01-01', upcoming: () => null, sortLists: (l: any[]) => l,
    intlLocale: () => 'zh-TW', profilePath: () => '/u/x', fetchGiftPicks: async () => ({ products: [] }), CONTRIBUTION_STATUS: {},
  })) vi.stubGlobal(k, v)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); api.mockReset(); $fetch.mockReset() })

const friendsData = () => ({ friends: [], outgoing: [], incoming: [{ id: 'r1', user: { id: 'u2', display_name: 'Bob' } }] })

it('好友頁：接受立刻移到好友清單並扣徽章，失敗插回並顯示錯誤', async () => {
  const post = deferred()
  api.mockImplementation((path: string, o?: any) => o?.method === 'POST' ? post.promise : Promise.resolve(path === '/friends' ? friendsData() : path === '/friends/requests/count' ? { incoming: 1 } : { events: [], birthdays: [] }))
  await show(Friends)
  const { count } = useFriendRequests()
  expect(count.value).toBe(1)
  await click('接受')
  expect(button('接受')).toBeUndefined()
  expect(button('解除好友')).toBeDefined()
  expect(count.value).toBe(0)
  post.reject(new Error('boom')); await settle()
  expect(button('接受')).toBeDefined()
  expect(button('解除好友')).toBeUndefined()
  expect(count.value).toBe(1)
  expect(mounted!.el.querySelector('[role=alert]')!.textContent).toBe('boom')
})

it('徽章：先前發出的 refresh 回應不蓋掉本地改過的值', async () => {
  const get = deferred()
  api.mockReturnValue(get.promise)
  const { count, set, refresh } = useFriendRequests()
  const p = refresh(true)
  set(0); get.resolve({ incoming: 5 }); await p
  expect(count.value).toBe(0)
})

it('個人頁：加好友立刻顯示已送出，失敗還原', async () => {
  const post = deferred()
  $fetch.mockResolvedValue({ relation: 'none', user: { id: 'u2', display_name: 'Bob', handle: 'bob' }, wishlists: [], donations: [] })
  api.mockReturnValue(post.promise)
  await show(Profile)
  await click('送出好友邀請')
  expect(button('送出好友邀請')).toBeUndefined()
  expect(button('取消邀請')).toBeDefined()
  post.reject(new Error('boom')); await settle()
  expect(button('送出好友邀請')).toBeDefined()
  expect(mounted!.el.textContent).toContain('boom')
})
