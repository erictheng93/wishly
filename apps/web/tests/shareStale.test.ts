// @vitest-environment happy-dom
import { afterEach, expect, it, vi } from 'vitest'
import { computed, defineComponent, h, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, Suspense, watch } from 'vue'
import Share from '../app/pages/s/[slug].vue'
import { deriveDisplayStatus, LIVE_TTL, mergeItemEvent, noteLive, overlayLive, type LiveSeen } from '../app/utils/crowdfund'
import { mount } from './vueHarness'

let mounted: ReturnType<typeof mount> | undefined
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals() })
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v: any) => void; const promise = new Promise<any>(r => { resolve = r }); return { promise, resolve } }

it('overlayLive：未過期的即時資料蓋過舊副本、刪除的不復活，過期後以重抓為準', () => {
  const seen: LiveSeen = new Map()
  const stale = [{ id: 'a', qty_needed: 4, qty_claimed: 0 }, { id: 'b', qty_needed: 1, qty_claimed: 0 }]
  noteLive(seen, 'a', { qty_claimed: 3 }, 1000)
  noteLive(seen, 'b', { deleted: true }, 1000)
  expect(overlayLive(stale, seen, 1000 + LIVE_TTL - 1)).toEqual([{ id: 'a', qty_needed: 4, qty_claimed: 3, progress_percent: 75 }])
  expect(overlayLive(stale, seen, 1000 + LIVE_TTL)).toEqual(stale)
  expect(seen.size).toBe(0)
})

it('分享頁：「知道了」立刻隱藏、晚到的 loadMine 不讓它回來、失敗放回並顯示錯誤', async () => {
  const mine = { claims: [{ claim: { id: 'c1', item_id: 'q', status: 'reserved', qty: 1 }, wishlist: { slug: 's' }, item_changed_at: 'T1' }] }
  const late = deferred(), none = () => {}
  let reject!: (e: unknown) => void, gets = 0, patches = 0
  const api = vi.fn((_: string, o?: any) => {
    if (o) { patches++; return new Promise((_, r) => { reject = r }) }
    return gets++ ? late.promise : Promise.resolve(mine)
  })
  const list = { slug: 's', title: 'T', visibility: 'public', completion: {}, items: [{ id: 'q', funding_mode: 'quantity' }] }
  for (const [k, v] of Object.entries({
    computed, nextTick, onBeforeUnmount, onMounted, ref, watch,
    useRoute: () => ({ params: { slug: 's' }, query: {}, fullPath: '/s/s' }), useRuntimeConfig: () => ({ public: { apiBase: '', siteUrl: '' } }),
    useGuest: () => ({ api }), useApi: () => ({ api: vi.fn() }), useAuth: () => ({ user: ref(null) }),
    useFetch: async () => ({ data: ref(list), error: ref(null), refresh: none }),
    useHead: none, useSeoMeta: none, useRequestURL: () => new URL('http://x'), ldScript: none, listLd: none, ownItems: () => [], INDEX_MIN_ITEMS: 0,
    noteUnavailable: none, isRestricted: () => false, needsCredsFetch: () => false, deriveDisplayStatus, createLiveRefresh: () => ({ start: none, stop: none }),
    useAuthHint: () => ref(true), nativeHeaders: () => ({}), getGuestToken: () => null, getPref: () => '1', isLineBrowser: () => false,
    rememberVia: none, currentVia: none, $fetch: async () => ({ id: 'me' }), loginUrl: () => '/login', trackIfAnonymous: none,
    usePwaContext: () => ({ context: ref(null) }), useOnboarding: () => ({ refresh: none }),
  })) vi.stubGlobal(k, v)
  let sheet: any
  const blank = { render: () => null }
  const stubs = {
    ...Object.fromEntries(['GuestTop', 'NuxtLink', 'UiIcon', 'GuestDialog', 'GuestSupportCard', 'GuestReportSheet', 'GuestInstallHint', 'GuestFundSheet'].map(n => [n, blank])),
    GuestItemCard: defineComponent({ props: ['item', 'mine'], emits: ['ack', 'claim'], setup: (p, { emit }) => () => h('li', [
      p.mine?.item_changed_at ? h('button', { class: 'ack', onClick: () => emit('ack') }) : null,
      h('button', { class: 'claim', onClick: () => emit('claim') }),
    ]) }),
    GuestClaimSheet: defineComponent({ emits: ['switch-edit'], setup: (_, { emit }) => { sheet = emit; return () => null } }),
  }
  mounted = mount({ render: () => h(Suspense, null, { default: () => h(Share) }) }, {}, stubs, { coverSrc: () => '', liveLabel: String, fmtPts: String, fmtTime: String })
  await settle()
  const ack = () => mounted!.el.querySelector<HTMLButtonElement>('.ack')
  mounted.el.querySelector<HTMLButtonElement>('.claim')!.click(); await settle()
  sheet('switch-edit') // 觸發一次較晚回來的 loadMine
  ack()!.click(); await settle()
  expect(ack()).toBeNull()
  late.resolve(mine); await settle()
  expect(ack()).toBeNull()
  expect(patches).toBe(1)
  reject({ detail: 'boom' }); await settle()
  expect(ack()).not.toBeNull()
  expect(mounted.el.querySelector('[role=alert]')!.textContent).toBe('boom')
})

it('分享頁：舊副本不蓋掉即時數字、較舊的帶憑證回應丟棄、sheet 取即時資料、達標即時顯示', async () => {
  const qty = (claimed: number) => ({ id: 'q', title: 'Q', funding_mode: 'quantity', qty_needed: 5, qty_claimed: claimed, qty_remaining: 5 - claimed })
  const fund = (pledged: number) => ({ id: 'f', title: 'F', funding_mode: 'crowdfund', target_points: 100, pledged_points: pledged, funding_status: 'open', display_status: 'open' })
  const list = (claimed: number) => ({ slug: 's', title: 'T', visibility: 'public', completion: { item_count: 0, completion_pct: 0 }, items: [qty(claimed), fund(0)] })
  const fetched = shallowRef(list(0))
  const first = deferred(), second = deferred()
  const creds = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
  let live: any
  const none = () => {}
  for (const [k, v] of Object.entries({
    computed, nextTick, onBeforeUnmount, onMounted, ref, watch,
    useRoute: () => ({ params: { slug: 's' }, query: {}, fullPath: '/s/s' }),
    useRuntimeConfig: () => ({ public: { apiBase: '', siteUrl: '' } }),
    useGuest: () => ({ api: vi.fn() }), useApi: () => ({ api: vi.fn() }), useAuth: () => ({ user: ref(null) }),
    useFetch: async () => ({ data: fetched, error: ref(null), refresh: async () => { fetched.value = list(0) } }),
    useHead: none, useSeoMeta: none, useRequestURL: () => new URL('http://x'), ldScript: none, listLd: none, ownItems: () => [], INDEX_MIN_ITEMS: 0,
    noteUnavailable: none, fetchListWithCreds: creds, isRestricted: () => false, needsCredsFetch: () => false, deriveDisplayStatus, mergeItemEvent, noteLive, overlayLive,
    createLiveRefresh: (o: any) => { live = o; return { start: none, stop: none } },
    useAuthHint: () => ref(true), nativeHeaders: () => ({}), getGuestToken: () => null, getPref: () => '1', isLineBrowser: () => false,
    rememberVia: none, currentVia: none, trackShareView: none, $fetch: async () => ({ id: 'me' }),
    loginUrl: () => '/login', navigateTo: none, trackIfAnonymous: none, apiErrMsg: String, errMsg: String, mapsUrl: String, intlLocale: () => 'zh-TW', displayStatusLabel: String,
    usePwaContext: () => ({ context: ref(null) }), useOnboarding: () => ({ refresh: none }), fmtPts: String, fmtTime: String, liveLabel: String,
  })) vi.stubGlobal(k, v)

  let sheet: any, fundSheet: any
  const blank = { render: () => null }
  const card = defineComponent({
    props: ['item'], emits: ['claim', 'fund'],
    setup: (p, { emit }) => () => h('li', { id: p.item.id }, [
      `${p.item.id}:${p.item.qty_claimed ?? deriveDisplayStatus(p.item)}`,
      h('button', { onClick: () => emit(p.item.id === 'q' ? 'claim' : 'fund') }, 'go'),
    ]),
  })
  const stubs = {
    ...Object.fromEntries(['GuestTop', 'NuxtLink', 'UiIcon', 'GuestDialog', 'GuestSupportCard', 'GuestReportSheet', 'GuestInstallHint'].map(n => [n, blank])),
    GuestItemCard: card,
    GuestClaimSheet: defineComponent({ props: ['item'], emits: ['done', 'stale'], setup: (p, { emit }) => { sheet = { p, emit }; return () => null } }),
    GuestFundSheet: defineComponent({ props: ['item'], emits: ['done'], setup: (_, { emit }) => { fundSheet = { emit }; return () => null } }),
  }
  mounted = mount({ render: () => h(Suspense, null, { default: () => h(Share) }) }, {}, stubs, { coverSrc: () => '', localizedPath: (p: string) => p, liveLabel: String, apiErrMsg: String, mapsUrl: String, intlLocale: () => 'zh-TW', fmtPts: String, fmtTime: String, isLineBrowser: () => false })
  await settle()
  const text = (id: string) => mounted!.el.querySelector(`#${id}`)!.firstChild!.textContent

  // 其他人的即時事件之後，邊緣舊副本重抓不可蓋回去
  live.onEvent('item.updated', { item_id: 'q', qty_claimed: 2, qty_remaining: 3 })
  await settle()
  expect(text('q')).toBe('q:2')

  mounted.el.querySelector<HTMLButtonElement>('#q button')!.click(); await settle()
  sheet.emit('stale', 1); await settle()
  expect(sheet.p.item.qty_remaining).toBe(1)
  expect(text('q')).toBe('q:4')
  sheet.emit('done', { claim: { item_id: 'q', qty: 1 }, item: { id: 'q', qty_needed: 5, qty_claimed: 5, qty_remaining: 0 } })
  await settle()
  expect(creds).toHaveBeenCalledTimes(1) // 操作後改走帶憑證路徑
  expect(text('q')).toBe('q:5')

  live.refresh(); await settle()
  second.resolve(list(5)); await settle()
  first.resolve(list(1)); await settle() // 較舊的回應晚到
  expect(text('q')).toBe('q:5')

  creds.mockReturnValue(new Promise(none))
  mounted.el.querySelector<HTMLButtonElement>('#f button')!.click(); await settle()
  fundSheet.emit('done', { contribution: { points: 100 }, item: { id: 'f', target_points: 100, pledged_points: 100, funding_status: 'funded' } })
  await settle()
  expect(text('f')).toBe('f:funded')
})
