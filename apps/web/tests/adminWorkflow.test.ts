// @vitest-environment happy-dom
import { hasStaffRole, STAFF_ROLES } from '../app/utils/staffRoles'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, h, nextTick, onMounted, reactive, ref, watch } from 'vue'
import Orgs from '../app/pages/admin/orgs.vue'
import Index from '../app/pages/admin/index.vue'
import Analytics from '../app/pages/admin/analytics.vue'
import { fmtCount } from '../app/utils/analytics'
import Reports from '../app/pages/admin/reports.vue'
import Orders from '../app/pages/admin/orders.vue'
import { ORDER_STATUS, orderActions, fmtPts, fmtTime } from '../app/utils/crowdfund'
import { maskEmail } from '../app/utils/mask'
import { flush, input, mount } from './vueHarness'

const api = vi.fn()
const route = { query: {} as Record<string, any> }
const replace = vi.fn()
const mounted: ReturnType<typeof mount>[] = []
const stubs = {
  CreatorHeader: { template: '<header><slot /></header>' },
  CreatorStatusBadge: { template: '<span />' },
  NuxtLink: { props: ['to'], setup: (p: any, { slots }: any) => () => h('a', { href: p.to }, slots.default?.()) },
  CreatorConfirm: {
    props: ['open', 'title', 'text', 'error', 'disabled', 'busy'], emits: ['ok', 'close'],
    setup: (p: any, { slots, emit }: any) => () => p.open ? h('div', { class: 'confirm' }, [p.title, p.text, p.error, slots.default?.(), h('button', { class: 'ok', disabled: p.disabled || p.busy, onClick: () => emit('ok') }, 'ok'), h('button', { class: 'esc', onClick: () => emit('close') }, 'esc')]) : null,
  },
}
const settle = async () => { await flush(); await flush(); await nextTick() }
function show(c: any) { const m = mount(c, {}, stubs, { fmtCount, fmtTime, fmtPts, ORDER_STATUS, orderActions, label: (m: any, k: string) => m[k] }); mounted.push(m); return m.el }
beforeEach(() => {
  for (const [k, v] of Object.entries({ useCharityEnabled: async () => ref(true), ORDER_STATUS, orderActions, fmtPts, fmtCount, computed, nextTick, onMounted, reactive, ref, watch, definePageMeta: () => {}, useHead: () => {}, useApi: () => ({ api }), useAuth: () => ({ user: ref({ staff_roles: ['admin'] }) }), hasStaffRole, STAFF_ROLES, fmtTime: (v: any) => v, intlLocale: () => 'zh-TW', errMsg: (e: any) => e.message, maskEmail, useRoute: () => route, useRouter: () => ({ replace }) })) vi.stubGlobal(k, v)
  route.query = { view: 'rows' } // 檢舉頁預設依對象；既有逐筆測試明指檢視
})
afterEach(() => { mounted.splice(0).forEach(m => m.unmount()); vi.unstubAllGlobals(); api.mockReset(); replace.mockReset() })

it('待審組織沒有有效許可：開關開啟時顯示只能開公益清單的提示，有已核准未過期許可或審核中皆不顯示', async () => {
  const hint = async (status: string, permits: any[]) => {
    const org = { id: 'org', display_name: 'Org', verification_status: status }
    api.mockImplementation(async (url: string) => url === '/admin/orgs' ? { data: [org] } : { org, documents: [], permits, members: [] })
    const el = show(Orgs); await settle()
    el.querySelector<HTMLButtonElement>('article button')!.click(); await settle()
    return !!el.querySelector('[data-testid="no-permit-hint"]')
  }
  expect(await hint('pending', [])).toBe(true)
  expect(await hint('pending', [{ id: 'p', status: 'pending', valid_to: '2999-01-01' }])).toBe(true)
  expect(await hint('pending', [{ id: 'p', status: 'approved', valid_to: '2000-01-01' }])).toBe(true)
  expect(await hint('pending', [{ id: 'p', status: 'approved', valid_to: '2999-01-01' }])).toBe(false)
  expect(await hint('verified', [])).toBe(false)
})
it('組織撤銷先填理由，第二次確認保留理由；許可直接下載對應文件', async () => {
  const org = { id: 'org', display_name: 'Org', verification_status: 'verified' }
  api.mockImplementation(async (url: string) => url === '/admin/orgs' ? { data: [org] } : { org, documents: [{ id: 'doc', kind: 'permit', content_type: 'application/pdf' }], permits: [{ id: 'permit', permit_no: 'P-123', status: 'approved', document_id: 'doc' }], members: [] })
  const el = show(Orgs); await settle()
  el.querySelector<HTMLButtonElement>('article button')!.click(); await settle()
  expect(el.querySelector('[data-permit="permit"]')?.textContent).toContain('下載')
  const buttons = [...el.querySelectorAll<HTMLButtonElement>('article button')]
  buttons.at(-1)!.click(); await settle()
  expect(el.querySelector<HTMLButtonElement>('.confirm .ok')!.disabled).toBe(true)
  await input(el, '.confirm textarea', ' 📄不清楚 ')
  expect(el.querySelector<HTMLButtonElement>('.confirm .ok')!.disabled).toBe(true)
  await input(el, '.confirm textarea', '資格已失效')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(el.querySelector('.confirm')?.textContent).toContain('資格已失效')
  expect(el.querySelector('.confirm textarea')).toBeNull()
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/orgs/org/review', { method: 'POST', body: { decision: 'reject', expected_status: 'verified', note: '資格已失效' } })
})

it('許可退件遇到他人先核准時，重新載入許可並要求重新確認', async () => {
  const org = { id: 'org', display_name: 'Org', verification_status: 'verified' }
  let status = 'pending'
  api.mockImplementation(async (url: string) => {
    if (url === '/admin/orgs') return { data: [org] }
    if (url.endsWith('/review')) { status = 'approved'; throw Object.assign(new Error(), { code: 'INVALID_STATE' }) }
    return { org, documents: [], permits: [{ id: 'p', permit_no: 'P-1', status }], members: [] }
  })
  const el = show(Orgs); await settle()
  el.querySelector<HTMLButtonElement>('article button')!.click(); await settle()
  el.querySelector<HTMLButtonElement>('[data-permit="p"] button.danger')!.click(); await settle()
  await input(el, '.confirm textarea', '許可字號不符')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/permits/p/review', { method: 'POST', body: { decision: 'reject', expected_status: 'pending', note: '許可字號不符' } })
  expect(el.querySelector('.confirm')).toBeNull()
  expect(el.querySelector('[role="alert"]')?.textContent).toContain('此筆狀態已被他人更新')
  expect(el.querySelector('[data-permit="p"] button.danger')?.textContent).toContain('撤銷許可')
})

it('首頁導覽顯示六種待辦數字，包括零', async () => {
  api.mockImplementation(async (url: string) => url === '/admin/stats' ? { pending_orgs: 2, pending_permits: 3, pending_orders: 4, requested_refunds: 5, disputed_topups: 6, open_debts: 0, staff_mfa: 2 } : { data: [] })
  const el = show(Index); await settle()
  for (const [key, n] of Object.entries({ pending_orgs: 2, pending_permits: 3, pending_orders: 4, requested_refunds: 5, disputed_topups: 6, open_debts: 0 })) {
    expect(el.querySelector(`[data-testid="todo-${key}"]`)?.textContent).toContain(String(n))
  }
})

it('採購單只有點擊才取得收件資訊，隱藏後可重新查看', async () => {
  api.mockImplementation(async (url: string) => url.endsWith('/shipping-address') ? { recipient_name: '收件人', phone: '0912345678', address: '完整地址' } : { data: [{ id: 'order', status: 'pending', shipping_address: { recipient_name: '***', phone: '***', address: '***' } }] })
  const el = show(Orders); await settle()
  expect(api.mock.calls.some(([url]) => url.endsWith('/shipping-address'))).toBe(false)
  expect(el.textContent).not.toContain('完整地址')
  const clickText = async (text: string) => { [...el.querySelectorAll<HTMLButtonElement>('button')].find(b => b.textContent?.includes(text))!.click(); await settle() }
  await clickText('顯示收件資訊')
  expect(el.textContent).toContain('完整地址')
  expect(api).toHaveBeenCalledWith('/admin/orders/order/shipping-address')
  await clickText('隱藏收件資訊')
  expect(el.textContent).not.toContain('完整地址')
  await clickText('顯示收件資訊')
  expect(api.mock.calls.filter(([url]) => url.endsWith('/shipping-address'))).toHaveLength(2)
})

it('檢舉結案對話框送出備註，已結案列表顯示原備註', async () => {
  api.mockImplementation(async (url: string, opts: any) => {
    if (opts?.method === 'PATCH') return {}
    return { data: opts?.query?.status === 'open' ? [{ id: 'report', status: 'open', reason: 'other', wishlist: { id: 'w', slug: 'slug', title: 'List', moderation_status: 'ok', owner: { id: 'o', handle: null, display_name: 'Own' } } }] : [{ id: 'report', status: 'dismissed', reason: 'other', resolution_note: '查證後駁回', wishlist: { id: 'w', slug: 'slug', title: 'List', moderation_status: 'ok', owner: { id: 'o', handle: null, display_name: 'Own' } } }] }
  })
  const el = show(Reports); await settle()
  ;[...el.querySelectorAll<HTMLButtonElement>('article button')].find(b => b.textContent?.includes('駁回'))!.click(); await settle()
  expect(el.querySelector('.confirm textarea')).not.toBeNull()
  await input(el, '.confirm textarea', '查證後駁回')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/reports/report', { method: 'PATCH', body: { status: 'dismissed', note: '查證後駁回' } })
  const select = el.querySelector('select')!; select.value = 'dismissed'; select.dispatchEvent(new Event('change')); await settle()
  expect(el.textContent).toContain('查證後駁回')
})

it('收件資訊失敗維持遮罩；切換篩選後忽略舊的明文回應', async () => {
  let resolve!: (v: any) => void
  let attempts = 0
  api.mockImplementation((url: string) => {
    if (url.endsWith('/shipping-address')) {
      if (++attempts === 1) return Promise.reject(new Error('暫時無法讀取'))
      return new Promise(r => { resolve = r })
    }
    return Promise.resolve({ data: [{ id: 'order', status: 'pending', shipping_address: { recipient_name: '***', phone: '***', address: '***' } }] })
  })
  const el = show(Orders); await settle()
  const reveal = () => [...el.querySelectorAll<HTMLButtonElement>('button')].find(b => b.textContent?.includes('顯示收件資訊'))!
  reveal().click(); await settle()
  expect(el.textContent).toContain('暫時無法讀取')
  expect(reveal().disabled).toBe(false)
  reveal().click(); await settle()
  expect(reveal().disabled).toBe(true)
  const select = el.querySelector('select')!; select.value = 'placed'; select.dispatchEvent(new Event('change')); await settle()
  resolve({ recipient_name: '舊收件人', phone: '0912345678', address: '舊地址' }); await settle()
  expect(el.textContent).not.toContain('舊地址')
  expect(reveal().disabled).toBe(false)
})

it('檢舉結案送出中按 Esc：對話框關閉，失敗顯示在頁面，之後可再開', async () => {
  let fail!: (e: Error) => void
  api.mockImplementation((url: string, opts: any) => {
    if (opts?.method === 'PATCH') return new Promise((_, rej) => { fail = rej })
    return Promise.resolve({ data: [{ id: 'report', status: 'open', reason: 'other', wishlist: { id: 'w', slug: 'slug', title: 'List', moderation_status: 'ok', owner: { id: 'o', handle: null, display_name: 'Own' } } }] })
  })
  const el = show(Reports); await settle()
  const openIt = async () => { [...el.querySelectorAll<HTMLButtonElement>('article button')].find(b => b.textContent?.includes('駁回'))!.click(); await settle() }
  await openIt()
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  el.querySelector<HTMLButtonElement>('.confirm .esc')!.click(); await settle()
  expect(el.querySelector('.confirm')).toBeNull()
  fail(new Error('結案失敗')); await settle()
  expect(el.textContent).toContain('結案失敗')
  await openIt()
  expect(el.querySelector('.confirm')).not.toBeNull()
})

it('首頁徽章連結：爭議與許可有待辦才帶篩選，否則維持原頁', async () => {
  const hrefs = async (stats: any) => {
    api.mockImplementation(async (url: string) => url === '/admin/stats' ? { staff_mfa: 2, ...stats } : { data: [] })
    const el = show(Index); await settle()
    const href = (id: string) => el.querySelector(`[data-testid="todo-${id}"]`)!.closest('a')!.getAttribute('href')
    return [href('disputed_topups'), href('pending_orgs')]
  }
  expect(await hrefs({ disputed_topups: 2, pending_orgs: 0, pending_permits: 3 })).toEqual(['/admin/finance?tab=transactions&status=disputed', '/admin/orgs?status=pending_permits'])
  expect(await hrefs({ disputed_topups: 0, pending_orgs: 1, pending_permits: 3 })).toEqual(['/admin/finance', '/admin/orgs'])
  expect(await hrefs({ disputed_topups: 0, pending_orgs: 0, pending_permits: 0 })).toEqual(['/admin/finance', '/admin/orgs'])
})

it('組織審核頁：網址 status 只接受已知值', async () => {
  api.mockResolvedValue({ data: [] })
  route.query = { status: 'pending_permits' }
  show(Orgs); await settle()
  expect(api.mock.calls[0][1].query.status).toBe('pending_permits')
  api.mockClear(); route.query = { status: 'bogus' }
  show(Orgs); await settle()
  expect(api.mock.calls[0][1].query.status).toBe('pending')
})

it('組織審核頁：?open= 展開指定組織（不在目前頁也會以詳情補上），撤銷二次確認顯示上線據點數', async () => {
  const org = { id: 'o2', display_name: 'Far', verification_status: 'verified', live_sites: 2 }
  api.mockImplementation(async (url: string) => url === '/admin/orgs' ? { data: [] } : { org, documents: [], permits: [], members: [] })
  route.query = { status: 'verified', open: 'o2' }
  const el = show(Orgs); await settle(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/orgs/o2')
  expect(el.querySelector('[data-org="o2"]')).not.toBeNull()
  ;[...el.querySelectorAll<HTMLButtonElement>('article button')].at(-1)!.click(); await settle()
  await input(el, '.confirm textarea', '查證為假冒組織')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(el.querySelector('.confirm')!.textContent).toContain('2 個救災據點')
})

const future = new Date(Date.now() + 3 * 864e5).toISOString()
async function restoreSetup(org: any, restore?: any) {
  api.mockImplementation(async (url: string, opt?: any) => {
    if (url === '/admin/orgs') return { data: [org] }
    if (url.endsWith('/restore')) { if (restore instanceof Error) throw restore; return restore }
    return { org, documents: [], permits: [], members: [] }
  })
  const el = show(Orgs); await settle()
  el.querySelector<HTMLButtonElement>('article button')!.click(); await settle()
  return el
}

it('恢復認證：期限內才有按鈕，理由必填，送出後顯示結果與略過原因', async () => {
  const org = { id: 'org', display_name: 'Org', verification_status: 'rejected', revoked_at: 'x', restorable_until: future, revoke_paused_sites: 3 }
  const el = await restoreSetup(org, { org: { id: 'org' }, restored: ['a', 'b'], skipped: [{ slug: 'c', reason: 'permit_invalid' }, { slug: 'd', reason: 'weird' }] })
  expect(el.querySelector('[data-restore]')!.textContent).toContain('可於')
  el.querySelector<HTMLButtonElement>('[data-restore] button')!.click(); await settle()
  expect(el.querySelector('.confirm')!.textContent).toContain('3 個救災據點')
  expect(el.querySelector<HTMLButtonElement>('.confirm .ok')!.disabled).toBe(true)
  await input(el, '.confirm textarea', '誤判')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/orgs/org/restore', { method: 'POST', body: { reason: '誤判' } })
  const t = el.textContent!
  expect(t).toContain('已恢復認證：2 個據點重新上線')
  expect(t).toContain('c：許可已失效，需重新上傳許可後手動恢復')
  expect(t).toContain('d：weird')
})

it('恢復認證：超過期限只顯示說明、沒有按鈕', async () => {
  const el = await restoreSetup({ id: 'org', display_name: 'Org', verification_status: 'rejected', revoked_at: 'x', restorable_until: null })
  expect(el.querySelector('[data-restore]')).toBeNull()
  expect(el.querySelector('[data-restore-expired]')!.textContent).toContain('超過 7 天')
})

it('恢復認證：409 顯示伺服器訊息並保留對話框', async () => {
  const org = { id: 'org', display_name: 'Org', verification_status: 'rejected', revoked_at: 'x', restorable_until: future }
  const el = await restoreSetup(org, new Error('已超過可恢復期限'))
  el.querySelector<HTMLButtonElement>('[data-restore] button')!.click(); await settle()
  await input(el, '.confirm textarea', '誤判')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(el.querySelector('.confirm')!.textContent).toContain('已超過可恢復期限')
})

it('組織撤銷：後端拒絕理由格式時退回第一步，保留已輸入內容', async () => {
  const org = { id: 'org', display_name: 'Org', verification_status: 'verified' }
  api.mockImplementation(async (url: string) => {
    if (url === '/admin/orgs') return { data: [org] }
    if (url.endsWith('/review')) throw Object.assign(new Error('理由含不允許的字元'), { code: 'VALIDATION_FAILED', errors: [{ pointer: '/note' }] })
    return { org, documents: [], permits: [], members: [] }
  })
  const el = show(Orgs); await settle()
  el.querySelector<HTMLButtonElement>('article button')!.click(); await settle()
  ;[...el.querySelectorAll<HTMLButtonElement>('article button')].at(-1)!.click(); await settle()
  await input(el, '.confirm textarea', '含控制字元')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(el.querySelector<HTMLTextAreaElement>('.confirm textarea')!.value).toBe('含控制字元')
  expect(el.querySelector('.confirm')!.textContent).toContain('理由含不允許的字元')
})

it('訂單切換篩選時，較慢回來的舊請求不會蓋掉新列表', async () => {
  const row = (id: string, title: string, status: string) => ({ id, status, item: { title }, list: { title: 'L' } })
  let oldList!: (v: any) => void
  api.mockReturnValueOnce(new Promise(resolve => { oldList = resolve }))
    .mockResolvedValueOnce({ data: [row('new', '運送中訂單', 'shipped')], next_cursor: null })
  const el = show(Orders); await settle()
  const status = el.querySelector<HTMLSelectElement>('select')!
  status.value = 'shipped'; status.dispatchEvent(new Event('change', { bubbles: true }))
  await settle()
  oldList({ data: [row('old', '待下單訂單', 'pending')], next_cursor: 'stale' }); await settle()
  expect(el.textContent).toContain('運送中訂單')
  expect(el.textContent).not.toContain('待下單訂單')
})

it('檢舉頁：下架清單需理由並呼叫下架端點；已下架或已停權的對象不顯示處置鈕', async () => {
  const rows = [
    { id: 'r1', status: 'open', reason: 'scam', reporter: 'guest', target_open_count: 3, wishlist: { id: 'w1', slug: 's1', title: '清單一', moderation_status: 'ok', owner: { id: 'o', handle: 'h', display_name: 'Own' } } },
    { id: 'r2', status: 'open', reason: 'other', reporter: 'user', target_open_count: 1, wishlist: { id: 'w2', slug: 's2', title: '清單二', moderation_status: 'hidden', owner: { id: 'o', handle: null, display_name: 'Own' } } },
    { id: 'r3', status: 'open', reason: 'other', reporter: 'user', target_open_count: 1, user: { id: 'u3', handle: null, display_name: '被停權者', suspended: true } },
    { id: 'r4', status: 'open', reason: 'other', reporter: 'user', target_open_count: 1, user: { id: 'u4', handle: 'x', display_name: '使用者四', suspended: false } },
  ]
  api.mockImplementation(async (_u: string, opts: any) => opts?.method === 'PATCH' ? {} : { data: rows, next_cursor: null })
  const el = show(Reports); await settle()
  const cards = [...el.querySelectorAll('article')]
  expect(cards[0].querySelector('[data-testid="more-open"]')?.textContent).toContain('3')
  expect(cards[1].textContent).not.toContain('下架清單')
  expect(cards[2].textContent).not.toContain('停權使用者')
  const btn = (c: Element, t: string) => [...c.querySelectorAll<HTMLButtonElement>('button')].find(b => b.textContent?.includes(t))!
  btn(cards[0], '下架清單').click(); await settle()
  expect(el.querySelector<HTMLButtonElement>('.confirm .ok')!.disabled).toBe(true)
  await input(el, '.confirm textarea', '詐騙')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/wishlists/w1/moderation', { method: 'PATCH', body: { moderation_status: 'hidden', reason: '詐騙' } })
  btn(cards[3], '停權使用者').click(); await settle()
  await input(el, '.confirm textarea', '騷擾')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/users/u4', { method: 'PATCH', body: { blocked: true, reason: '騷擾' } })
})

it('首頁待處理檢舉數連到檢舉頁', async () => {
  api.mockImplementation(async (url: string) => url === '/admin/stats' ? { staff_mfa: 2, open_reports: 4, open_support_requests: 7 } : { data: [] })
  const el = show(Index); await settle()
  expect(el.querySelector('[data-testid="todo-open_support_requests"]')!.textContent).toContain('7')
  expect(el.querySelector('[data-testid="todo-open_support_requests"]')!.closest('a')!.getAttribute('href')).toBe('/admin/support')
  expect(el.querySelector('[data-testid="stat-open_reports"] a')?.getAttribute('href')).toBe('/admin/reports')
  expect(el.querySelector('[data-testid="todo-open_reports"]')!.closest('a')!.getAttribute('href')).toBe('/admin/reports')
})

it('檢舉頁：快照、檢舉者統計與旗標、品項名稱；已結案仍可恢復清單／解除停權', async () => {
  const items = Array.from({ length: 12 }, (_, i) => ({ id: `i${i}`, title: `品${i}`, description: null, product_url: null, image_url: null }))
  const rows = [
    { id: 'a', status: 'actioned', reason: 'scam', reporter: 'user', target_open_count: 0, item_id: 'i1', item: { id: 'i1', title: '現名', deleted: true },
      reporter_user: { id: 'ru', handle: 'rep', display_name: '檢舉人' }, reporter_stats: { total: 4, dismissed: 3 },
      snapshot: { title: '當時標題', description: null, cover_image_url: null, items, item: items[1] },
      wishlist: { id: 'w1', slug: 's1', title: '清單一', moderation_status: 'hidden', owner: { id: 'o', handle: 'h', display_name: 'Own' } } },
    { id: 'b', status: 'dismissed', reason: 'other', reporter: 'user', target_open_count: 0, snapshot: null, reporter_user: null, reporter_stats: null,
      user: { id: 'u2', handle: null, display_name: '被停權者', suspended: true } },
    { id: 'c', status: 'open', reason: 'other', reporter: 'user', target_open_count: 1, reporter_user: { id: 'r2', handle: null, display_name: '乙' }, reporter_stats: { total: 10, dismissed: 1 },
      snapshot: { display_name: '舊名', handle: 'old', bio: '舊簡介', avatar_url: null }, user: { id: 'u3', handle: null, display_name: '新名', suspended: false } },
  ]
  api.mockImplementation(async (_u: string, opts: any) => opts?.method === 'PATCH' ? {} : { data: rows, next_cursor: null })
  const el = show(Reports); await settle()
  const cards = [...el.querySelectorAll('article')]
  expect(cards[0].textContent).toContain('品項：現名（已刪除）')
  expect(cards[0].textContent).toContain('此檢舉者共 4 筆，駁回 3 筆')
  expect(cards[0].querySelector('a[href="/u/rep"]')).not.toBeNull()
  expect(cards[0].querySelector('[data-testid="reporter-flag"]')).not.toBeNull()
  expect(cards[0].querySelector('[data-testid="snapshot-item"]')!.textContent).toContain('品1')
  expect(cards[0].textContent).toContain('＋2 項')
  expect(cards[1].textContent).toContain('（舊檢舉，無快照）')
  expect(cards[2].textContent).toContain('舊簡介')
  expect(cards[2].querySelector('[data-testid="reporter-flag"]')).toBeNull()
  const btn = (c: Element, t: string) => [...c.querySelectorAll<HTMLButtonElement>('button')].find(b => b.textContent?.includes(t))!
  btn(cards[0], '恢復清單').click(); await settle()
  expect(el.querySelector<HTMLButtonElement>('.confirm .ok')!.disabled).toBe(true)
  await input(el, '.confirm textarea', '誤判')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/wishlists/w1/moderation', { method: 'PATCH', body: { moderation_status: 'ok', reason: '誤判' } })
  btn(cards[1], '解除停權').click(); await settle()
  await input(el, '.confirm textarea', '申訴成立')
  el.querySelector<HTMLButtonElement>('.confirm .ok')!.click(); await settle()
  expect(api).toHaveBeenCalledWith('/admin/users/u2', { method: 'PATCH', body: { blocked: false, reason: '申訴成立' } })
  expect(btn(cards[2], '解除停權')).toBeUndefined()
})

const wl = { id: 'w', slug: 'slug', title: 'List', moderation_status: 'ok', owner: { id: 'own', handle: null, display_name: 'Own' } }
const orgT = { id: 'org', slug: 'helpers', display_name: 'Helpers', verification_status: 'verified' }

it('檢舉頁預設依對象：顯示筆數與原因，查看 N 筆帶對象篩選切到逐筆，可移除', async () => {
  route.query = {}
  api.mockImplementation(async (url: string, o: any) => url === '/admin/reports/targets'
    ? { data: [{ kind: 'wishlist', wishlist: wl, count: 3, reasons: ['scam', 'other'], first_at: '2026-11-01T00:00:00Z', latest_at: '2026-11-02T00:00:00Z' }, { kind: 'org', org: orgT, count: 2, reasons: ['scam'], first_at: '2026-11-01T00:00:00Z', latest_at: '2026-11-02T00:00:00Z' }], next_offset: null }
    : { data: [], next_cursor: null })
  const el = show(Reports); await settle()
  expect(api.mock.calls[0]![0]).toBe('/admin/reports/targets')
  expect(el.textContent).toContain('疑似詐騙、其他')
  expect(el.querySelector('[data-testid="target"] a')!.getAttribute('href')).toBe('/s/slug')
  el.querySelectorAll<HTMLButtonElement>('[data-testid="drill"]')[1]!.click(); await settle()
  expect(api).toHaveBeenLastCalledWith('/admin/reports', { query: expect.objectContaining({ status: 'open', org_id: 'org' }) })
  expect(replace).toHaveBeenLastCalledWith({ query: expect.objectContaining({ view: 'rows', target_kind: 'org', target_id: 'org' }) })
  expect(el.querySelector('[data-testid="target-chip"]')?.textContent).toContain('Helpers')
  el.querySelector<HTMLButtonElement>('[data-testid="chip-clear"]')!.click(); await settle()
  expect(el.querySelector('[data-testid="target-chip"]')).toBeNull()
  expect(api.mock.calls.at(-1)![1].query.org_id).toBeUndefined()
})

it('檢舉頁篩選從網址還原，變更後寫回網址並用於請求；分頁用 next_offset', async () => {
  route.query = { view: 'targets', reason: 'scam', from: '2026-11-01' }
  api.mockImplementation(async (_u: string, o: any) => ({ data: [{ kind: 'user', user: { id: 'u', handle: 'h', display_name: 'U', suspended: true }, count: 1, reasons: ['scam'], first_at: '2026-11-01T00:00:00Z', latest_at: '2026-11-01T00:00:00Z' }], next_offset: o.query.offset ? null : 50 }))
  const el = show(Reports); await settle()
  expect(api.mock.calls[0]![1].query).toMatchObject({ reason: 'scam', from: '2026-11-01', to: undefined })
  expect(el.querySelector<HTMLSelectElement>('[data-testid="f-reason"]')!.value).toBe('scam')
  await input(el, '[data-testid="f-to"]', '2026-11-03'); await settle()
  expect(replace).toHaveBeenLastCalledWith({ query: expect.objectContaining({ reason: 'scam', from: '2026-11-01', to: '2026-11-03' }) })
  expect(api.mock.calls.at(-1)![1].query.to).toBe('2026-11-03')
  ;[...el.querySelectorAll<HTMLButtonElement>('button')].find(b => b.textContent?.includes('載入更多'))!.click(); await settle()
  expect(api.mock.calls.at(-1)![1].query.offset).toBe(50)
  expect(el.querySelectorAll('[data-testid="target"]')).toHaveLength(2)
})

it('處置紀錄：展開才載入，顯示統計、近期檢舉與停權紀錄', async () => {
  api.mockImplementation(async (url: string) => url === '/admin/users/own/moderation-history'
    ? { counts: { total: 5, open: 1, actioned: 3, dismissed: 1 }, recent: [{ id: 'x', target: 'wishlist', wishlist: { id: 'w', slug: 'old', title: '舊清單' }, reason: 'scam', status: 'actioned', created_at: '2026-10-01T00:00:00Z' }], suspensions: [{ at: '2026-10-02T00:00:00Z', blocked: true, reason: '詐騙', staff: { id: 's', display_name: '小編' } }] }
    : { data: [{ id: 'report', status: 'open', reason: 'other', wishlist: wl }] })
  const el = show(Reports); await settle()
  expect(api.mock.calls.some(([u]) => u.includes('moderation-history'))).toBe(false)
  el.querySelector<HTMLButtonElement>('[data-testid="hist-toggle"]')!.click(); await settle()
  expect(el.querySelector('[data-testid="hist-counts"]')!.textContent).toContain('共 5 筆（待處理 1・已處理 3・已駁回 1）')
  expect(el.querySelector('[data-testid="hist"] a')!.getAttribute('href')).toBe('/s/old')
  expect(el.querySelector('[data-testid="hist"]')!.textContent).toMatch(/停權・詐騙・操作者：小編/)
  el.querySelector<HTMLButtonElement>('[data-testid="hist-toggle"]')!.click(); await settle()
  el.querySelector<HTMLButtonElement>('[data-testid="hist-toggle"]')!.click(); await settle()
  expect(api.mock.calls.filter(([u]) => u.includes('moderation-history'))).toHaveLength(1)
})

it('組織檢舉：顯示組織、快照與上線據點數，撤銷改連到組織審核頁（不在檢舉頁直接撤銷）', async () => {
  api.mockImplementation(async () => ({ data: [{ id: 'r', status: 'open', reason: 'scam', org: { ...orgT, live_sites: 3 }, snapshot: { display_name: 'Helpers', slug: 'helpers', description: '簡介' } }] }))
  const el = show(Reports); await settle()
  expect(el.querySelector('article a')!.getAttribute('href')).toBe('/o/helpers')
  expect(el.querySelector('[data-testid="org-snapshot"]')!.textContent).toContain('簡介')
  expect(el.querySelector('[data-testid="org-live"]')!.textContent).toContain('3')
  expect(el.querySelector('[data-testid="hist-toggle"]')).toBeNull()
  expect([...el.querySelectorAll('article button')].some(b => b.textContent?.includes('撤銷組織'))).toBe(false)
  const go = [...el.querySelectorAll('article a')].find(a => a.textContent?.includes('前往組織審核'))!
  expect(go.getAttribute('href')).toContain('/admin/orgs')
  expect(go.getAttribute('href')).toContain(`open=${orgT.id}`)
})

it('營運分頁依區間載入金額與時數，尚無審核紀錄顯示無資料', async () => {
  route.query = { tab: 'operations' }
  api.mockResolvedValue({
    range: { from: '2026-10-01', to: '2026-10-30', days: 30 }, gross: 1200,
    refunds: { count: 2, amount: 150 }, chargebacks: { count: 1, amount: 75 },
    points_issued: 1300, points_spent: 800, avg_delivery_hours: 12.5, avg_org_review_hours: null,
  })
  const el = show(Analytics); await settle()
  expect(api).toHaveBeenCalledWith('/admin/finance/operations', { query: { days: 30 } })
  expect([...el.querySelectorAll('dd')].map(d => d.textContent)).toEqual(['NT$ 1,200', '1,300', '800', 'NT$ 150', 'NT$ 75', '12.5', '—'])
  expect(el.textContent).toContain('2 筆')
  ;[...el.querySelectorAll('button')].find(b => b.textContent?.includes('90'))!.click(); await settle()
  expect(api).toHaveBeenLastCalledWith('/admin/finance/operations', { query: { days: 90 } })
})

it('非金流人員造訪營運分頁網址時只查一般分析', async () => {
  route.query = { tab: 'operations' }
  vi.stubGlobal('useAuth', () => ({ user: ref({ staff_roles: ['support'] }) }))
  api.mockReturnValue(new Promise(() => {}))
  const el = show(Analytics); await settle()
  expect(api.mock.calls.map(([url]) => url)).toEqual(['/admin/analytics'])
  expect(el.textContent).not.toContain('營運／金流')
})
