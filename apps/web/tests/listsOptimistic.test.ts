// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, defineComponent, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, watch } from 'vue'
import Dashboard from '../app/pages/dashboard/index.vue'
import Progress from '../app/pages/lists/[id]/progress.vue'
import Welcome from '../app/pages/welcome.vue'
import Guide from '../app/components/OnboardingGuide.vue'
import ImageUploader from '../app/components/creator/ImageUploader.vue'
import { onTourPage, TOUR_STEPS, tourTarget, useOnboarding } from '../app/composables/useOnboarding'
import { stripLocale } from '../app/utils/localized'
import { mount } from './vueHarness'

type Call = { path: string, method: string, query: any, resolve: (v?: any) => void, reject: (e: any) => void }
let calls: Call[] = []
let mounted: ReturnType<typeof mount> | undefined
let live: () => void
const user = ref<any>(null), navigateTo = vi.fn()
const api = vi.fn((path: string, o: any = {}) => new Promise<any>((resolve, reject) => { calls.push({ path, method: o.method ?? 'GET', query: o.query, resolve, reject }) }))
const settle = async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); await nextTick() }
const find = (method: string, path: string) => calls.filter(c => c.method === method && c.path === path).at(-1)!
const button = (text: string, root: Element = mounted!.el) => [...root.querySelectorAll('button')].find(b => b.textContent!.trim() === text)!
const fail = (m: string) => new Error(m)

let confirms: any[] = []
const blank = { render: () => null }
const Sheet = defineComponent({ props: ['open', 'busy'], setup: (p, { slots }) => () => p.open ? h('div', { class: 'sheet' }, slots.default!()) : null })
const stubs = {
  ...Object.fromEntries(['UiIcon', 'SupportLink', 'CreatorStatusBadge', 'CreatorAccountNudge', 'CreatorThankYouCard'].map(n => [n, blank])),
  NuxtLink: defineComponent({ setup: (_, { slots }) => () => h('a', { href: '#' }, slots.default?.()) }),
  CreatorHeader: defineComponent({ setup: (_, { slots }) => () => h('header', [slots['title-actions']?.(), slots.default?.()]) }),
  CreatorConfirm: defineComponent({ props: ['open', 'busy', 'error'], emits: ['ok', 'close'], setup: (p, { emit }) => { confirms.push({ p, emit }); return () => null } }),
  CreatorSheet: Sheet,
}
beforeEach(() => {
  calls = []; confirms = []; user.value = null
  const states = new Map<string, any>()
  for (const [k, v] of Object.entries({
    computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, watch, onTourPage, TOUR_STEPS, tourTarget, stripLocale, useOnboarding,
    definePageMeta: () => {}, useHead: () => {}, useRoute: () => ({ params: { id: 'w1' }, path: '/dashboard' }), useApi: () => ({ api }), useAuth: () => ({ user, fetchMe: async () => user.value }), useAuthHint: () => ref(true),
    useState: (k: string, init: () => any) => states.get(k) ?? states.set(k, ref(init())).get(k), navigateTo,
    useWishlistEvents: (_: any, cb: () => void) => { live = cb; return { status: ref('live') } }, errMsg: (e: any) => e.message, activeBlockMsg: () => null, daysInMonth: () => 31, isValidHandle: () => true, confirm: () => true,
  })) vi.stubGlobal(k, v)
  sessionStorage.clear()
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); vi.restoreAllMocks(); vi.useRealTimers(); api.mockClear(); navigateTo.mockClear() })

const list = (id: string, status: string) => ({ id, title: id, status, completion: {} })
const cards = () => [...mounted!.el.querySelectorAll('.dsh-title')].map(e => e.textContent)
const dash = async (data: any[], next: string | null = null) => {
  mounted = mount(Dashboard, {}, stubs, { coverSrc: () => '' })
  await settle()
  find('GET', '/wishlists').resolve({ data, next_cursor: next }); await settle()
}

it('我的清單：封存等待成功後就地移除，保留其他列與已載入的分頁', async () => {
  await dash([list('w3', 'active'), list('w2', 'active')], 'c')
  button('載入更多').click(); await settle()
  find('GET', '/wishlists').resolve({ data: [list('w1', 'active')], next_cursor: null }); await settle()
  button('封存', mounted!.el.querySelectorAll('article')[1]!).click(); await settle()
  confirms[0].emit('ok'); await settle()
  expect(cards()).toEqual(['w3', 'w2', 'w1'])
  const gets = calls.length
  find('DELETE', '/wishlists/w2').resolve(); await settle()
  expect(cards()).toEqual(['w3', 'w1'])
  expect(calls).toHaveLength(gets) // 不重抓第一頁
  expect(document.activeElement?.textContent).toBe('w1')
})

it('我的清單：取消封存立刻移除，失敗插回原位並在該列顯示錯誤', async () => {
  await dash([])
  button('已封存的清單').click(); await settle()
  find('GET', '/wishlists').resolve({ data: ['w3', 'w2', 'w1'].map(x => list(x, 'archived')), next_cursor: null }); await settle()
  const click = async (id: string) => { button('取消封存', [...mounted!.el.querySelectorAll('article')].find(a => a.textContent!.includes(id))!).click(); await settle() }
  await click('w2'); await click('w3')
  expect(cards()).toEqual(['w1'])
  find('PATCH', '/wishlists/w3').resolve({}); await settle()
  find('PATCH', '/wishlists/w2').reject(fail('封存失敗')); await settle()
  expect(cards()).toEqual(['w2', 'w1'])
  expect(mounted!.el.querySelector('article [role=alert]')!.textContent).toBe('封存失敗')
})

it('我的清單：寫入前發出的「載入更多」晚到，不把已移走的列帶回來', async () => {
  await dash([])
  button('已封存的清單').click(); await settle()
  find('GET', '/wishlists').resolve({ data: [list('w2', 'archived')], next_cursor: 'c' }); await settle()
  button('取消封存').click(); await settle() // 清空後自動載入下一頁
  const old = find('GET', '/wishlists')
  find('PATCH', '/wishlists/w2').resolve({}); await settle()
  old.resolve({ data: [list('w2', 'archived')], next_cursor: null }); await settle()
  expect(cards()).toEqual([])
  find('GET', '/wishlists').resolve({ data: [list('w1', 'archived')], next_cursor: null }); await settle()
  expect(cards()).toEqual(['w1'])
})

it('進度頁：每筆認領各自停用，SSE 重抓不提早恢復，成功後就地更新、錯誤在該筆', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'] })
  const board = () => ({ items: [{ item_id: 'i', title: 'I', qty_needed: 3, qty_claimed: 3 }], totals: { item_count: 1, qty_claimed: 3 }, claims: ['a', 'b'].map(id => ({ id, item_id: 'i', qty: 1, claimer_name: id, status: 'reserved' })) })
  mounted = mount(Progress, {}, stubs, { fmtPts: String, fmtTime: String })
  await settle()
  find('GET', '/wishlists/w1').resolve({ wishlist: { title: 'T' } }); await settle()
  find('GET', '/wishlists/w1/dashboard').resolve(board()); await settle()
  const row = (k: number) => mounted!.el.querySelectorAll('.c-list>li')[k]!
  const off = (k: number) => button('標為已送達', row(k))?.disabled
  button('標為已送達', row(0)).click(); await settle()
  button('標為已送達', row(1)).click(); await settle()
  expect([off(0), off(1)]).toEqual([true, true])
  live(); await vi.advanceTimersByTimeAsync(500); await settle()
  find('GET', '/wishlists/w1/dashboard').resolve(board()); await settle()
  expect([off(0), off(1)]).toEqual([true, true])
  find('PATCH', '/claims/a').resolve({}); await settle()
  expect([off(0), off(1)]).toEqual([undefined, true]) // 重抓未回，該筆已是新狀態
  find('PATCH', '/claims/b').reject(fail('送不出去')); await settle()
  expect(off(1)).toBe(false)
  expect([row(0).textContent!.includes('送不出去'), row(1).textContent!.includes('送不出去')]).toEqual([false, true])
})

const tour = (more: any = {}) => ({ done: false, current: 'item', wishlist_id: null, steps: [], ...more })

it('導覽條：關閉立刻隱藏，途中的重抓不蓋回，失敗還原並顯示錯誤', async () => {
  user.value = { id: 'u', onboarding_done: false }
  mounted = mount(Guide, {}, stubs)
  await settle()
  find('GET', '/me/onboarding').resolve(tour()); await settle()
  const bar = () => mounted!.el.querySelector('aside')
  useOnboarding().refresh()
  ;(bar()!.querySelector('.tour-skip') as HTMLElement).click(); await settle()
  expect(bar()).toBeNull()
  find('GET', '/me/onboarding').resolve(tour()); await settle()
  expect(bar()).toBeNull()
  find('PATCH', '/me/onboarding').reject(fail('關不掉')); await settle()
  expect(bar()!.querySelector('[role=alert]')!.textContent).toBe('關不掉')
})

it('導覽總覽：跳過立刻導頁，失敗還原旗標', async () => {
  user.value = { id: 'u', onboarding_done: false }
  mounted = mount(Welcome, {}, stubs)
  await settle()
  find('GET', '/me/onboarding').resolve(tour()); await settle()
  mounted.el.querySelector<HTMLElement>('.wl-skip button')!.click(); await settle()
  expect(navigateTo).toHaveBeenCalledWith('/dashboard')
  expect(user.value.onboarding_done).toBe(true)
  find('PATCH', '/me/onboarding').reject(fail('x')); await settle()
  expect(user.value.onboarding_done).toBe(false)
  expect(useOnboarding().active.value).toBe(true)
})

it('選圖後立刻預覽，失敗還原上一張，object URL 都有釋放', async () => {
  let n = 0
  const live = new Set<string>()
  vi.spyOn(URL, 'createObjectURL').mockImplementation(() => { const u = `blob:${++n}`; live.add(u); return u })
  vi.spyOn(URL, 'revokeObjectURL').mockImplementation((u) => { live.delete(u) })
  vi.stubGlobal('createImageBitmap', () => Promise.reject(new Error('x')))
  vi.stubGlobal('CreatorApiError', class extends Error {})
  vi.stubGlobal('fetch', async () => ({ ok: true }))
  mounted = mount(ImageUploader, { purpose: 'item' })
  const pick = async () => {
    const field = mounted!.el.querySelector<HTMLInputElement>('input[type=file]')!
    Object.defineProperty(field, 'files', { configurable: true, value: [new File(['a'], 'a.png', { type: 'image/png' })] })
    field.dispatchEvent(new Event('change')); await settle()
  }
  const src = () => mounted!.el.querySelector('img')?.getAttribute('src')
  await pick()
  expect(src()).toBe('blob:1')
  expect(mounted.el.querySelector('[role=status]')).not.toBeNull()
  find('POST', '/uploads/presign').resolve({ upload_url: 'u', object_key: 'k' }); await settle()
  find('POST', '/uploads/confirm').resolve(); await settle()
  await pick()
  expect(src()).toBe('blob:2')
  find('POST', '/uploads/presign').reject(fail('壞了')); await settle()
  expect(src()).toBe('blob:1')
  expect(mounted.el.querySelector('[role=alert]')!.textContent).toContain('壞了')
  expect([...live]).toEqual(['blob:1'])
  mounted.unmount(); mounted = undefined
  expect(live.size).toBe(0)
})
