// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, Suspense, watch } from 'vue'
import Explore from '../app/pages/explore.vue'
import Notifications from '../app/pages/me/notifications.vue'
import Progress from '../app/pages/lists/[id]/progress.vue'
import { mount } from './vueHarness'

const api = vi.fn()
const route = reactive({ params: { id: 'w1' }, query: {} as Record<string, any> })
let mounted: ReturnType<typeof mount> | undefined
const stubs = Object.fromEntries(['GuestTop', 'NuxtLink', 'UiIcon', 'CreatorHeader', 'CreatorSheet'].map(n => [n, { render: () => null }]))
const settle = async () => { for (let i = 0; i < 10; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v: any) => void; const promise = new Promise<any>(r => { resolve = r }); return { promise, resolve } }
const button = (text: string) => [...mounted!.el.querySelectorAll('button')].find(b => b.textContent === text)!

beforeEach(() => {
  route.query = {}
  for (const [k, v] of Object.entries({
    computed, onBeforeUnmount, onMounted, ref, watch, definePageMeta: () => {}, useHead: () => {}, useSeoMeta: () => {}, useRoute: () => route, useRouter: () => ({ replace: () => {} }),
    useApi: () => ({ api }), useInbox: () => ({ unread: ref(0), version: ref(0), items: ref([]), fresh: (get: () => Promise<unknown>, live: () => boolean) => get().then(r => live() ? r : undefined) }), errMsg: (e: any) => e.message, intlLocale: () => 'zh-TW',
  })) vi.stubGlobal(k, v)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); vi.useRealTimers(); api.mockReset() })

it('探索頁：載入更多途中換篩選，舊篩選的結果不接上去', async () => {
  const old = deferred()
  const page = (title: string, next: number | null) => ({ wishlists: [{ slug: title, title, type: 'personal', completion_pct: 0 }], next_page: next })
  const data = shallowRef(page('first', 2))
  for (const [k, v] of Object.entries({
    useRuntimeConfig: () => ({ public: { apiBase: '' } }), useOrgsEnabled: async () => ref(true),
    useAsyncData: async (_: string, __: unknown, o: any) => { watch(o.watch[0], () => { data.value = page('relief', 3) }); return { data, error: ref(null), refresh: () => {} } },
    $fetch: () => old.promise,
  })) vi.stubGlobal(k, v)
  mounted = mount({ render: () => h(Suspense, null, { default: () => h(Explore) }) }, {}, stubs, { coverSrc: () => '' })
  await settle()
  button('載入更多').click(); await settle()
  button('公益清單').click(); await settle()
  old.resolve(page('stale', 9)); await settle()
  expect(mounted.el.querySelectorAll('article')).toHaveLength(1)
  expect(button('載入更多').disabled).toBe(false)
})

it('通知頁：快速切分頁時，較早的回應晚到不蓋掉新分頁', async () => {
  const old = deferred(), fresh = deferred()
  api.mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise)
  mounted = mount(Notifications, {}, stubs)
  route.query = { category: 'gifts' }; await settle()
  const res = (title: string) => ({ items: [{ id: title, title, created_at: '2026-01-01T00:00:00Z' }], next_cursor: null, unread: 0 })
  old.resolve(res('old-tab')); await settle()
  expect(mounted.el.textContent).not.toContain('old-tab') // 新分頁仍在載入
  expect(mounted.el.querySelector('[role="status"]')).not.toBeNull()
  fresh.resolve(res('new-tab')); await settle()
  expect(mounted.el.textContent).toContain('new-tab')
  expect(mounted.el.querySelector('[role="status"]')).toBeNull()
})

const locked = () => ({ surprise_locked: true, unlock_at: new Date(Date.now() - 60_000).toISOString(), items: [], totals: {} })
function progressGlobals() {
  vi.stubGlobal('useWishlistEvents', () => ({ status: ref('live') }))
}

it('進度頁：用戶端時鐘較快時延後 5 秒重抓，卸載後停止', async () => {
  vi.useFakeTimers()
  progressGlobals()
  let n = 0 // 上限 20：沒修好時會背靠背連打，避免測試卡死
  api.mockImplementation((path: string) => path.endsWith('/dashboard') ? (++n > 20 ? new Promise(() => {}) : Promise.resolve(locked())) : Promise.resolve({ wishlist: {} }))
  mounted = mount(Progress, {}, stubs)
  await vi.advanceTimersByTimeAsync(0)
  expect(n).toBe(1)
  await vi.advanceTimersByTimeAsync(5000)
  expect(n).toBe(2)
  expect(vi.getTimerCount()).toBe(1) // 只剩下一次延遲重抓，interval 已停
  mounted.unmount(); mounted = undefined
  expect(vi.getTimerCount()).toBe(0)
})

it('進度頁：卸載後才回來的請求不重開計時器', async () => {
  vi.useFakeTimers()
  progressGlobals()
  const dash = deferred()
  let n = 0 // 同上：只讓第一次回應，沒修好時不會無限連打
  api.mockImplementation((path: string) => path.endsWith('/dashboard') ? (n++ ? new Promise(() => {}) : dash.promise) : Promise.resolve({ wishlist: {} }))
  mounted = mount(Progress, {}, stubs)
  await vi.advanceTimersByTimeAsync(0)
  mounted.unmount(); mounted = undefined
  dash.resolve(locked())
  await vi.advanceTimersByTimeAsync(0)
  expect(vi.getTimerCount()).toBe(0)
})
