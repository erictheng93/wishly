// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, defineComponent, h, nextTick, onMounted, reactive, ref, Suspense, watch } from 'vue'
import Claims from '../app/pages/me/claims.vue'
import Wallet from '../app/pages/me/wallet.vue'
import Refund from '../app/pages/me/refund.vue'
import { mount, submit, input } from './vueHarness'

const api = vi.fn(), creds = vi.fn()
let mounted: ReturnType<typeof mount> | undefined, confirmed: (() => void) | undefined
const settle = async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v?: any) => void, reject!: (e: any) => void; const promise = new Promise<any>((a, b) => { resolve = a; reject = b }); return { promise, resolve, reject } }
const fail = (m: string) => Object.assign(new Error(m), { detail: m })
const $ = <T = HTMLElement>(s: string) => mounted!.el.querySelector(s) as T
const click = async (s: string) => { $(s).click(); await settle() }
const pick = async (s: string, v: string) => { const el = $<HTMLSelectElement>(s); el.value = v; el.dispatchEvent(new Event('change')); await settle() }
const blank = { render: () => null }
const stubs = {
  ...Object.fromEntries(['GuestTop', 'NuxtLink', 'CreatorQr', 'SupportLink', 'CreatorHeader'].map(n => [n, blank])),
  CreatorConfirm: defineComponent({ props: ['open', 'title'], emits: ['ok', 'close'], setup: (p, { emit }) => () => p.open ? h('button', { class: 'js-ok', onClick: () => emit('ok') }, p.title) : null }),
}
const show = async (c: any) => { mounted = mount({ render: () => h(Suspense, null, { default: () => h(c) }) }, {}, stubs, { fmtPts: String, fmtTime: String, label: (_: unknown, v: string) => v, CONTRIBUTION_STATUS: {}, LEDGER_TYPE: {}, displayStatusLabel: String, siteOrigin: () => '', receiptQrUrl: () => '' }); await settle() }

beforeEach(() => {
  for (const [k, v] of Object.entries({
    computed, nextTick, onMounted, reactive, ref, watch,
    definePageMeta: () => {}, useHead: () => {}, useSeoMeta: () => {}, useRoute: () => ({ query: {}, fullPath: '/me/claims' }),
    useGuest: () => ({ api }), useApi: () => ({ api, base: '' }), useAuth: () => ({ user: ref(null), fetchMe: async () => null }), useRuntimeConfig: () => ({ public: { apiBase: '' } }),
    errMsg: (e: any) => e.message, fmtPts: String, fmtTime: String, label: (_: unknown, v: string) => v, CONTRIBUTION_STATUS: {}, LEDGER_TYPE: {}, displayStatusLabel: String,
    deriveDisplayStatus: () => 'open', fetchListWithCreds: creds, setGuestToken: () => {}, siteOrigin: () => '', receiptQrUrl: () => '', confirm: () => true,
  })) vi.stubGlobal(k, v)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); api.mockReset(); creds.mockReset() })

const claimRow = () => ({ claim: { id: 'c1', item_id: 'i1', qty: 1, status: 'reserved', visibility: 'friends' }, item: { title: 'T' }, wishlist: { slug: 's', title: 'W', status: 'active' }, item_changed_at: '2027-01-01' })
const claimsApi = (sends: ReturnType<typeof deferred>[]) => api.mockImplementation((_: string, o?: any) => {
  if (!o?.method) return Promise.resolve({ claims: [claimRow()], guest: { display_name: 'a', is_user: true }, next_cursor: null })
  const d = deferred(); sends.push(d); return d.promise
})

it('認捐：已購買立刻生效、進行中不可送已送達、失敗還原並顯示在該列', async () => {
  const sends: ReturnType<typeof deferred>[] = []
  claimsApi(sends); await show(Claims)
  const badge = () => $('.g-badge').textContent
  const before = badge(), btn = $('.js-advance')
  await click('.js-advance')
  expect(badge()).not.toBe(before)
  await click('.js-advance'); await click('.js-cancel')
  expect(sends.length).toBe(1)
  sends[0]!.reject(fail('boom')); await settle()
  expect(badge()).toBe(before)
  expect($('.g-item [role=alert]').textContent).toBe('boom')
  expect($('.js-advance')).toBe(btn)
})

it('認捐：可見度與「知道了」樂觀；整份 claim 的回應不蓋掉進行中的欄位', async () => {
  const sends: ReturnType<typeof deferred>[] = []
  claimsApi(sends); await show(Claims)
  await click('.js-item-changed button')
  expect($('.js-item-changed')).toBeNull()
  await pick('.g-vis select', 'private')
  await click('.js-advance')
  sends[0]!.reject(fail('ack')); await settle()
  expect($('.js-item-changed')).not.toBeNull()
  sends[2]!.resolve({ claim: { id: 'c1', status: 'purchased', visibility: 'friends' } }); await settle()
  expect($<HTMLSelectElement>('.g-vis select').value).toBe('private')
  sends[1]!.reject(fail('vis')); await settle()
  expect($<HTMLSelectElement>('.g-vis select').value).toBe('friends')
  expect($('.g-item [role=alert]').textContent).toBe('vis')
})

const pledge = (id: string) => ({ contribution: { id, points: 10, status: 'pledged', visibility: 'friends' }, item: { id: `item-${id}`, title: id }, wishlist: { slug: 's', title: 'W' }, can_withdraw: true, can_reallocate: true })
const wallet = { balance: 100, held_points: 20, cash_refundable_balance: 50, status: 'active' }

it('錢包：可見度樂觀且逐列；撤回後保留「載入更多」的資料，晚到的轉投候選丟棄', async () => {
  const patch = deferred()
  let withdrawn = false
  api.mockImplementation((path: string, o?: any) => {
    if (o?.method === 'PATCH') return patch.promise
    if (o?.method === 'DELETE') { withdrawn = true; return Promise.resolve({ contribution: { ...pledge('b').contribution, status: 'released' }, wallet: { balance: 110 } }) }
    if (path === '/wallet') return withdrawn ? Promise.reject(new Error('refetch')) : Promise.resolve({ wallet, data: [], next_cursor: null })
    return Promise.resolve(o?.query?.cursor ? { data: [pledge('a')], next_cursor: null } : { data: [pledge('b')], next_cursor: 'b' })
  })
  await show(Wallet)
  await click('button.block')
  const cards = () => [...mounted!.el.querySelectorAll('.w-pledge')]
  expect(cards().length).toBe(2)
  await pick('.w-pledge select', 'private')
  const selects = () => [...mounted!.el.querySelectorAll<HTMLSelectElement>('.w-pledge select')]
  expect(selects().map(s => [s.value, s.disabled])).toEqual([['private', false], ['friends', false]])
  patch.reject(new Error('boom')); await settle()
  expect(selects()[0]!.value).toBe('friends')
  expect(cards()[0]!.querySelector('[role=alert]')!.textContent).toBe('boom')

  const slow = deferred(), fast = deferred()
  creds.mockReturnValueOnce(slow.promise).mockReturnValueOnce(fast.promise)
  const reallocBtn = (i: number) => cards()[i]!.querySelector<HTMLButtonElement>('button.c-btn:not(.danger)')!
  reallocBtn(0).click(); reallocBtn(1).click(); await settle()
  fast.resolve({ items: [] }); slow.resolve({ items: [{ id: 'x', funding_mode: 'crowdfund', title: 'STALE', remaining_points: 1 }] }); await settle()
  expect(mounted!.el.textContent).not.toContain('STALE')

  await click('.w-pledge button.danger'); await click('.js-ok')
  expect(cards().length).toBe(2)
  expect(cards()[0]!.querySelector('.c-badge')!.textContent).toBe('released')
  expect($('.c-big').textContent).toBe('110')
  expect($('[data-testid=refresh-retry]')).not.toBeNull()
})

it('退款：成功後重抓失敗，可退點數仍更新並可重試', async () => {
  let posted = false
  api.mockImplementation((path: string, o?: any) => {
    if (o?.method === 'POST') { posted = true; return Promise.resolve({ request: { id: 'r', amount: 30, status: 'requested' }, wallet: { balance: 70 } }) }
    if (path === '/wallet') return posted ? Promise.reject(new Error('down')) : Promise.resolve({ wallet })
    return Promise.resolve({ requests: [] })
  })
  await show(Refund)
  await input(mounted!.el, '#rf-amount', '30')
  await submit(mounted!.el); await settle()
  expect($('[data-testid=refundable]').textContent).toBe('20')
  expect($('[role=alert]').textContent).toContain('down')
})
