// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, h, nextTick, onMounted, reactive, ref, watch } from 'vue'
import Reports from '../app/pages/admin/reports.vue'
import Support from '../app/pages/admin/support.vue'
import Index from '../app/pages/admin/index.vue'
import Orders from '../app/pages/admin/orders.vue'
import Orgs from '../app/pages/admin/orgs.vue'
import Catalog from '../app/pages/admin/catalog.vue'
import SupportThread from '../app/components/SupportThread.vue'
import { buildOrderPatch, ORDER_STATUS, orderActions, fmtPts } from '../app/utils/crowdfund'
import { hasStaffRole, STAFF_ROLES } from '../app/utils/staffRoles'
import { maskEmail } from '../app/utils/mask'
import { t } from './setup'
import { input, mount, submit } from './vueHarness'

const api = vi.fn()
const route = { query: {} as Record<string, any> }
let mounted: ReturnType<typeof mount> | undefined
const none = { render: () => null }
const stubs = {
  CreatorHeader: none, CreatorStatusBadge: none, CreatorImageUploader: none, InterestPicker: none, UiIcon: none, SupportThread: none,
  NuxtLink: { setup: (_: any, { slots }: any) => () => h('a', slots.default?.()) },
  CreatorSheet: { props: ['open'], setup: (p: any, { slots }: any) => () => p.open ? h('div', { class: 'sheet' }, slots.default?.()) : null },
  CreatorConfirm: {
    props: ['open', 'error'], emits: ['ok'],
    setup: (p: any, { slots, emit }: any) => () => p.open ? h('div', { class: 'confirm' }, [p.error, slots.default?.(), h('button', { class: 'ok', onClick: () => emit('ok') }, 'ok')]) : null,
  },
}
const settle = async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v?: any) => void, reject!: (e: Error) => void; const promise = new Promise<any>((a, b) => { resolve = a; reject = b }); return { promise, resolve, reject } }
const $$ = <T extends Element = HTMLButtonElement>(s: string) => [...mounted!.el.querySelectorAll<T>(s)]
const click = async (text: string, scope = 'button') => { $$(scope).find(b => b.textContent?.includes(text))!.click(); await settle() }
const ok = async () => { $$('.confirm .ok')[0]!.click(); await settle() }
const gets = (path: string) => api.mock.calls.filter(([u, o]) => u === path && !o?.method).length
const show = async (c: any, props: any = {}) => { mounted = mount(c, props, stubs, { ORDER_STATUS, orderActions, fmtPts, maskEmail, fmtTime: (v: any) => v, label: (m: any, k: string) => m[k] }); await settle() }

beforeEach(() => {
  route.query = { view: 'rows' }
  for (const [k, v] of Object.entries({
    computed, nextTick, onMounted, reactive, ref, watch, buildOrderPatch, ORDER_STATUS, orderActions, fmtPts, STAFF_ROLES, hasStaffRole, maskEmail,
    useCharityEnabled: async () => ref(false), definePageMeta: () => {}, useHead: () => {}, useApi: () => ({ api }), useAuth: () => ({ user: ref({ staff_roles: ['admin'] }) }),
    useI18n: () => ({ t: (k: string) => k }), useRoute: () => route, useRouter: () => ({ replace: () => {} }),
    fmtTime: (v: any) => v, intlLocale: () => 'zh-TW', errMsg: (e: any) => e.message, workdaysWaited: () => 0, isReviewOverdue: () => false,
  })) vi.stubGlobal(k, v)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); api.mockReset() })

const report = (id: string) => ({ id, status: 'open', reason: 'other', target_open_count: 3, wishlist: { id: 'w', slug: 's', title: `T${id}`, moderation_status: 'ok', owner: { id: 'o', display_name: 'O' } } })

it('檢舉：駁回當下移除並扣同對象件數，可連續處理；失敗插回原位、保留備註', async () => {
  const sends: ReturnType<typeof deferred>[] = []
  api.mockImplementation((_: string, o?: any) => {
    if (o?.method === 'PATCH') { const d = deferred(); sends.push(d); return d.promise }
    return Promise.resolve({ data: [report('a'), report('b'), report('c')] })
  })
  await show(Reports)
  const titles = () => $$<HTMLElement>('article a[href="/s/s"]').map(a => a.textContent)
  const dismiss = async (i: number, note: string) => { [...$$('article')[i]!.querySelectorAll('button')].find(b => b.textContent === t('admin.reports.dismiss'))!.click(); await settle(); await input(mounted!.el, '.confirm textarea', note); await ok() }
  await dismiss(1, 'memo')
  expect(titles()).toEqual(['Ta', 'Tc'])
  expect(mounted!.el.querySelector('.confirm')).toBeNull()
  expect($$<HTMLElement>('[data-testid="more-open"]')[0]!.textContent).toMatch(/2/)
  await dismiss(0, '') // 第一筆還沒回應
  expect(titles()).toEqual(['Tc'])
  sends[0]!.reject(new Error('boom')); await settle()
  expect(titles()).toEqual(['Tb', 'Tc'])
  expect($$('article')[0]!.querySelector('[role="alert"]')!.textContent).toBe('boom')
  sends[1]!.resolve({ target_open_count: 2 }); await settle()
  expect($$<HTMLElement>('[data-testid="more-open"]')[0]!.textContent).toMatch(/2/)
  ;[...$$('article')[0]!.querySelectorAll('button')].find(b => b.textContent === t('admin.reports.dismiss'))!.click(); await settle()
  expect(mounted!.el.querySelector<HTMLTextAreaElement>('.confirm textarea')!.value).toBe('memo')
  expect(gets('/admin/reports')).toBe(1)
})

it('檢舉：請求中切換篩選，失敗不插回別的清單；舊回應不帶回已結案列', async () => {
  const send = deferred()
  api.mockImplementation((_: string, o?: any) => o?.method === 'PATCH' ? send.promise : Promise.resolve({ data: o.query.status === 'open' ? [report('a')] : [] }))
  await show(Reports)
  await click(t('admin.reports.dismiss'), 'article button'); await ok()
  const select = $$<HTMLSelectElement>('select')[0]!
  select.value = 'actioned'; select.dispatchEvent(new Event('change')); await settle()
  send.reject(new Error('boom')); await settle()
  expect($$('article')).toHaveLength(0)
  expect(mounted!.el.textContent).toContain('boom')
})

it('檢舉：停權只改受影響列、不重抓，並重載展開中的處置紀錄', async () => {
  const user = { id: 'u', display_name: 'U', suspended: false }
  api.mockImplementation(async (url: string, o?: any) => {
    if (o?.method) return {}
    if (url.endsWith('/moderation-history')) return { counts: {}, recent: [], suspensions: [] }
    return { data: [{ id: 'a', status: 'open', reason: 'other', user: { ...user } }] }
  })
  await show(Reports)
  await click(t('admin.reports.history'), 'article button')
  await click(t('admin.reports.suspendUser'), 'article button')
  await input(mounted!.el, '.confirm textarea', 'r'); await ok()
  expect($$('article')).toHaveLength(0)
  expect(gets('/admin/reports')).toBe(1)
  expect(gets('/admin/users/u/moderation-history')).toBe(2)
})

it('客服：指派當下生效且只鎖該列，失敗還原並在該列顯示錯誤；結案後離開待回覆清單', async () => {
  const send = deferred()
  const ticket = (id: string) => ({ id, status: 'open', kind: 'member', category: 'other', user: { id: 'u', display_name: id }, assignee_id: null })
  api.mockImplementation((url: string, o?: any) => {
    if (url.endsWith('/assignees')) return Promise.resolve({ data: [{ id: 's', display_name: 'Alex' }] })
    if (url.endsWith('/assignment')) return send.promise
    if (o?.method === 'PATCH') return Promise.resolve({ ...ticket('t2'), status: 'closed' })
    return Promise.resolve({ data: [ticket('t1'), ticket('t2')] })
  })
  await show(Support)
  const [a, b] = $$<HTMLSelectElement>('article select')
  a!.value = 's'; a!.dispatchEvent(new Event('change')); await settle()
  expect([a!.value, b!.disabled]).toEqual(['s', false])
  send.reject(new Error('boom')); await settle()
  expect(a!.value).toBe('')
  expect($$('article')[0]!.querySelector('[role="alert"]')!.textContent).toBe('boom')
  $$('article')[1]!.querySelector<HTMLButtonElement>('button.primary')!.click(); await settle()
  await input(mounted!.el, '.confirm textarea', 'ok'); await ok()
  expect($$('article')).toHaveLength(1)
  expect(gets('/admin/support-requests')).toBe(1)
})

it('首頁：清單下架與使用者停權只改該列，不重抓（也不套用未送出的輸入）', async () => {
  api.mockImplementation(async (url: string, o?: any) => {
    if (o?.method) return {}
    if (url === '/admin/stats') return { staff_mfa: 2 }
    if (url === '/admin/wishlists') return { data: [{ id: 'w', title: 'W', status: 'active', moderation_status: 'ok', owner: {} }] }
    return { data: [{ id: 'u', display_name: 'U', blocked: false, identities: [] }] }
  })
  await show(Index)
  await submit(mounted!.el); await settle()
  await input(mounted!.el, 'form input', 'typed')
  await click(t('admin.index.hide'), 'article button')
  await input(mounted!.el, '.confirm input', 'r'); await ok()
  expect(mounted!.el.querySelector('article')!.textContent).toContain(t('admin.index.restore'))
  expect(gets('/admin/wishlists')).toBe(1)
  await click(t('admin.index.tabs.users')); await submit(mounted!.el); await settle()
  await click(t('admin.index.users.block'), 'article button')
  await input(mounted!.el, '.confirm input', 'r'); await ok()
  expect(mounted!.el.querySelector('article')!.textContent).toContain(t('admin.index.users.unblock'))
  expect(gets('/admin/users')).toBe(1)
})

it('採購單與組織審核：成功後只更新該列、不重抓清單', async () => {
  api.mockImplementation(async (url: string, o?: any) => o?.method ? { status: 'delivered', updated_at: 'now' } : { data: [{ id: 'o', status: 'shipped', item: { title: 'I' } }] })
  await show(Orders)
  await click('admin.orders.action.delivered', 'article button'); await ok()
  expect(mounted!.el.textContent).toContain(t('admin.orders.deliveredAt'))
  expect(gets('/admin/orders')).toBe(1)
  mounted!.unmount(); api.mockReset(); route.query = {}
  const org = { id: 'g', display_name: 'G', verification_status: 'pending' }
  api.mockImplementation(async (url: string, o?: any) => {
    if (o?.method === 'POST') return { id: 'g', verification_status: 'verified' }
    return url === '/admin/orgs' ? { data: [{ ...org }] } : { org: { ...org, verification_status: api.mock.calls.some(c => c[1]?.method) ? 'verified' : 'pending' }, documents: [], permits: [], members: [] }
  })
  await show(Orgs)
  await click(t('admin.orgs.view'), 'article button')
  await click(t('admin.orgs.orgAction.approve'), 'article button'); await ok()
  expect(mounted!.el.querySelector('article .c-badge.verified')).not.toBeNull()
  expect(gets('/admin/orgs')).toBe(1)
})

it('精選商品後台：儲存以回應更新該列，不重抓', async () => {
  const brand = { id: 'b', name: 'Old', slug: 'b', active: true, sort_order: 0 }
  api.mockImplementation(async (url: string, o?: any) => {
    if (o?.method) return { brand: { ...brand, name: 'New' } }
    return url === '/admin/brands' ? { brands: [brand] } : { products: [] }
  })
  await show(Catalog)
  await click(t('admin.catalog.edit'), 'article button')
  await submit(mounted!.el); await settle()
  expect(mounted!.el.querySelector('article')!.textContent).toContain('New')
  expect(gets('/admin/brands')).toBe(1)
})

it('客服對話：送出成功但重抓失敗時，訊息仍在畫面上並可重試', async () => {
  let sent = false
  api.mockImplementation(async (_: string, o?: any) => {
    if (o?.method === 'POST') { sent = true; return { id: 'm' } }
    if (sent) throw new Error('offline')
    return { data: [] }
  })
  await show(SupportThread, { endpoint: '/admin/support-requests/r/messages', writable: true })
  await click(t('me.support.conversation'))
  await input(mounted!.el, 'textarea', 'hello'); await submit(mounted!.el); await settle()
  expect(mounted!.el.querySelector('.message')!.textContent).toContain('hello')
  expect(mounted!.el.querySelector('[role="alert"] button')).not.toBeNull()
})
