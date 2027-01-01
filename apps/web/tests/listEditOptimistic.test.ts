// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, defineComponent, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import Edit from '../app/pages/lists/[id]/edit.vue'
import ItemSheet from '../app/components/creator/ItemSheet.vue'
import { optimisticPending, optimisticSet } from '../app/utils/optimistic'
import { mount } from './vueHarness'

type Call = { path: string, method: string, body: any, resolve: (v?: any) => void, reject: (e: any) => void }
let calls: Call[] = []
let server: any
let mounted: ReturnType<typeof mount> | undefined
let sheet: any, cover: any, confirm: any
const settle = async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); await nextTick() }
// GET 立即回伺服器目前狀態（holdGet 時由測試放行），寫入一律由測試決定何時回應
let holdGet = false
const api = vi.fn((path: string, o: any = {}) => {
  if (!o.method && !holdGet) return Promise.resolve(structuredClone(server))
  return new Promise<any>((resolve, reject) => { calls.push({ path, method: o.method ?? 'GET', body: o.body, resolve, reject }) })
})
const sent = (method: string) => calls.filter(c => c.method === method)
const item = (id: string, more: any = {}) => ({ id, title: id, funding_mode: 'quantity', qty_needed: 1, qty_claimed: 0, priority: 'medium', updated_at: `${id}1`, ...more })
const err = (code: string, message = code) => Object.assign(new Error(message), { code })
const titles = () => [...mounted!.el.querySelectorAll('.ed-item strong')].map(e => e.textContent)
const button = (text: string) => [...mounted!.el.querySelectorAll('button')].find(b => b.textContent!.trim() === text)!
const title = () => mounted!.el.querySelector<HTMLInputElement>('#ed-settings input')!
const type = async (v: string) => { title().value = v; title().dispatchEvent(new Event('input')); await settle() }
const save = async () => { mounted!.el.querySelector('#ed-settings')!.dispatchEvent(new Event('submit', { cancelable: true })); await settle() }
const move = async (k: number, dir: '上移' | '下移') => { mounted!.el.querySelectorAll<HTMLElement>('.ed-item')[k]!.querySelector<HTMLElement>(`[aria-label="${dir}"]`)!.click(); await settle() }
const wl = (more: any = {}) => ({ id: 'w1', title: 'T', status: 'active', visibility: 'public', cover_preset: 'gift', claim_ttl_hours: 168, updated_at: 'v1', ...more })

const blank = { render: () => null }
const Sheet = defineComponent({ props: ['open'], setup: (q, { slots }) => () => q.open ? h('div', slots.default!()) : null })
const stubs = {
  CreatorSheet: Sheet,
  ...Object.fromEntries(['NuxtLink', 'UiIcon', 'SupportLink', 'CreatorStatusBadge', 'CreatorHeader', 'CreatorTtlPicker', 'CreatorVisibilityPicker', 'CreatorBirthdayNotify', 'CreatorShippingForm', 'CreatorSiteLocationPicker', 'CreatorReceiptSheet', 'CreatorQr'].map(n => [n, blank])),
  CreatorItemSheet: defineComponent({ props: ['open', 'item'], emits: ['saved', 'reload'], setup: (p, { emit }) => { sheet = { p, emit }; return () => null } }),
  CreatorCoverPicker: defineComponent({ props: ['preset', 'imageKey'], emits: ['update:preset', 'update:imageKey'], setup: (p, { emit }) => { cover = { p, emit }; return () => null } }),
  CreatorConfirm: defineComponent({ props: ['open', 'busy', 'error'], emits: ['ok', 'close'], setup: (p, { emit }) => { confirm ??= { p, emit }; return () => null } }),
}
async function show(list: any = {}, items = [item('a'), item('b'), item('c')]) {
  server = { wishlist: wl(list), items }
  mounted = mount(Edit, {}, stubs, { siteOrigin: () => '', mapsUrl: String, visDesc: String, fmtPts: String, fmtTime: String, taipeiToday: () => '2027-01-01' })
  await settle()
}

beforeEach(() => {
  calls = []; holdGet = false; confirm = undefined
  for (const [k, v] of Object.entries({
    computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch, optimisticPending, optimisticSet,
    definePageMeta: () => {}, useHead: () => {}, useRoute: () => ({ params: { id: 'w1' }, query: {}, path: '' }), useApi: () => ({ api }),
    useOnboarding: () => ({ refresh: () => {} }), errMsg: (e: any) => e.message, siteOrigin: () => '', toLocalInput: (v: any) => v ?? '', closesAtChange: (v: any) => v || null, taipeiToday: () => '2027-01-01',
    toTaipeiInput: (v: any) => v ?? '', parseListSlug: () => null, isCurrentSlug: () => true, CATEGORIES: [], URGENCIES: [],
  })) vi.stubGlobal(k, v)
  Element.prototype.scrollIntoView = vi.fn()
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); api.mockClear() })

it('排序：立即換位、只送最新順序；期間新增的品項一併送出且不丟失', async () => {
  await show()
  await move(0, '下移'); await move(1, '下移'); await move(0, '下移')
  expect(titles()).toEqual(['c', 'b', 'a'])
  expect(sent('POST')).toHaveLength(1)
  server.items = [...server.items, item('d')]
  sheet.emit('saved', false, item('d')) // 重抓回舊順序也不可蓋掉
  await settle()
  expect(titles()).toEqual(['c', 'b', 'a', 'd'])
  server.items = [item('b'), item('a'), item('c'), item('d')]
  sent('POST')[0]!.resolve(); await settle()
  expect(sent('POST')).toHaveLength(2)
  expect(sent('POST')[1]!.body).toEqual({ item_ids: ['c', 'b', 'a', 'd'] })
  sent('POST')[1]!.resolve(); await settle()
})

it('排序失敗：還原到伺服器確認的順序，重抓不清掉錯誤，排隊中的下一次仍以畫面為準', async () => {
  await show()
  await move(0, '下移')
  expect(titles()).toEqual(['b', 'a', 'c'])
  sent('POST')[0]!.reject(err('X', '排序失敗')); await settle()
  expect(titles()).toEqual(['a', 'b', 'c'])
  expect(mounted!.el.textContent).toContain('排序失敗')
  expect(Element.prototype.scrollIntoView).toHaveBeenCalled()

  await move(0, '下移'); await move(1, '下移')
  sent('POST')[1]!.reject(err('X', '第一個失敗')); await settle()
  expect(titles()).toEqual(['b', 'c', 'a'])
  expect(sent('POST')[2]!.body).toEqual({ item_ids: ['b', 'c', 'a'] })
  expect(mounted!.el.textContent).not.toContain('第一個失敗')
  sent('POST')[2]!.resolve(); await settle()
})

it('清單 PATCH 依序送出並用最新版本；進行中的按鈕停用', async () => {
  await show()
  await type('T2'); await save()
  expect(button('儲存設定').disabled).toBe(true)
  button('結束清單').click(); await settle()
  expect(button('結束清單').disabled).toBe(true)
  expect(sent('PATCH')).toHaveLength(1)
  sent('PATCH')[0]!.resolve(wl({ title: 'T2', updated_at: 'v2' })); await settle()
  expect(sent('PATCH')[1]!.body).toEqual({ status: 'closed', expected_updated_at: 'v2' })
  expect(button('儲存設定').disabled).toBe(false)
})

it('封面：連點只送最新一次、失敗還原選取；上傳的 key 保留可重試', async () => {
  await show()
  const pick = async (id: string) => { cover.emit('update:preset', id); cover.emit('update:imageKey', null); await settle() }
  await pick('baby'); await pick('travel'); await pick('gift')
  expect(cover.p.preset).toBe('gift')
  expect(sent('PATCH')).toHaveLength(1)
  sent('PATCH')[0]!.resolve(wl({ cover_preset: 'baby', updated_at: 'v2' })); await settle()
  expect(sent('PATCH')).toHaveLength(2) // 選回原本的圖也要送，伺服器已是 baby
  expect(sent('PATCH')[1]!.body).toEqual({ cover_preset: 'gift', cover_image_key: null, expected_updated_at: 'v2' })
  sent('PATCH')[1]!.reject(err('X', '封面失敗')); await settle()
  expect(cover.p.preset).toBe('baby')
  expect(mounted!.el.textContent).toContain('封面失敗')

  cover.emit('update:imageKey', 'covers/k'); cover.emit('update:preset', null); await settle()
  sent('PATCH')[2]!.reject(err('X', '封面失敗')); await settle()
  expect([cover.p.preset, cover.p.imageKey]).toEqual(['baby', 'covers/k'])
  expect(sent('PATCH')).toHaveLength(3) // 還原不可自動重送
  button('重試').click(); await settle()
  expect(sent('PATCH')[3]!.body).toMatchObject({ cover_image_key: 'covers/k', cover_preset: null })
  sent('PATCH')[3]!.resolve(wl({ cover_preset: null, updated_at: 'v3' })); await settle()
  expect(cover.p.imageKey).toBe(null)
})

it('寫入前發出的重抓晚到：不蓋回舊值與舊版本，改抓一次', async () => {
  await show()
  holdGet = true
  sheet.emit('saved', false); await settle()
  const old = structuredClone(server)
  cover.emit('update:preset', 'baby'); await settle()
  server.wishlist = wl({ cover_preset: 'baby', updated_at: 'v2' })
  sent('PATCH')[0]!.resolve(server.wishlist); await settle()
  sent('GET')[0]!.resolve(old); await settle()
  expect(cover.p.preset).toBe('baby')
  expect(sent('GET')).toHaveLength(2)
  sent('GET')[1]!.resolve(structuredClone(server)); await settle()
  button('結束清單').click(); await settle()
  expect(sent('PATCH')[1]!.body.expected_updated_at).toBe('v2')
})

it('未儲存的設定：自己的操作不造成假衝突；別處改過時要提示，重新載入保留輸入', async () => {
  await show()
  await type('mine')
  cover.emit('update:preset', 'baby'); await settle()
  sent('PATCH')[0]!.resolve(wl({ cover_preset: 'baby', updated_at: 'v2' })); await settle()
  // 別處改了說明與名稱，背景重抓把 w 推進到 v3
  server.wishlist = wl({ cover_preset: 'baby', title: 'theirs', description: 'new', updated_at: 'v3' })
  sheet.emit('saved', false, item('a')); await settle()
  expect(title().value).toBe('mine')
  await save()
  expect(sent('PATCH')[1]!.body).toMatchObject({ title: 'mine', expected_updated_at: 'v2' })
  sent('PATCH')[1]!.reject(err('STALE_VERSION')); await settle()
  button('重新載入').click(); await settle()
  expect(title().value).toBe('mine')
  expect(mounted!.el.querySelector<HTMLTextAreaElement>('#ed-settings textarea')!.value).toBe('new')
  expect(mounted!.el.textContent).toContain('你輸入的內容仍保留')
  await save()
  expect(sent('PATCH')[2]!.body).toMatchObject({ title: 'mine', description: 'new', expected_updated_at: 'v3' })
})

it('取消封存立即生效，失敗還原並顯示錯誤；較早的重抓不蓋回', async () => {
  await show({ status: 'archived' })
  button('取消封存').click(); await settle()
  expect(button('取消封存')).toBeUndefined()
  expect(document.activeElement?.textContent).toContain('清單已結束')
  sheet.emit('saved', false); await settle() // 重抓仍回 archived
  expect(button('取消封存')).toBeUndefined()
  sent('PATCH')[0]!.reject(err('X', '取消失敗')); await settle()
  expect(button('取消封存')).toBeDefined()
  expect(mounted!.el.textContent).toContain('取消失敗')
})

it('存品項就地併入並保留既有欄位；寫入前發出的重抓晚到不蓋掉', async () => {
  await show({}, [item('a', { funding_mode: 'support', support: { target: { title: '對方清單' }, points: 3, qty: 1 } })])
  holdGet = true
  sheet.emit('saved', false); await settle()
  const old = sent('GET')[0]!
  sheet.emit('saved', false, item('a', { title: 'A2', funding_mode: 'support' })); await settle()
  expect(titles()).toEqual(['A2'])
  expect(mounted!.el.textContent).toContain('對方清單')
  old.resolve(structuredClone(server)); await settle()
  expect(titles()).toEqual(['A2'])
})

it('刪除品項：等待成功後立即移除該列；失敗顯示原因', async () => {
  await show()
  holdGet = true
  mounted!.el.querySelectorAll<HTMLElement>('.ed-item .danger')[1]!.click(); await settle()
  confirm.emit('ok'); await settle()
  expect(titles()).toHaveLength(3)
  sent('DELETE')[0]!.reject(err('X', '刪除失敗')); await settle()
  expect([confirm.p.open, confirm.p.error]).toEqual([true, '刪除失敗'])
  confirm.emit('ok'); await settle()
  sent('DELETE')[1]!.resolve(); await settle()
  expect(titles()).toEqual(['a', 'c'])
  expect(confirm.p.open).toBe(false)
  expect(document.activeElement).toBe(mounted!.el.querySelectorAll('.ed-edit')[1])
})

it('據點狀態：等待期間維持新值並停用，失敗回到原值', async () => {
  await show({ type: 'relief', org_id: 'o1', event_id: null, site_status: 'active' })
  const sel = () => mounted!.el.querySelector<HTMLSelectElement>('[name=site_status]')!
  sel().value = 'paused'; sel().dispatchEvent(new Event('change')); await settle()
  expect([sel().value, sel().disabled]).toEqual(['paused', true])
  sent('PATCH')[0]!.reject(err('X', '改不了')); await settle()
  expect([sel().value, sel().disabled]).toEqual(['active', false])
  expect(mounted!.el.textContent).toContain('改不了')
})

it('分享面板自動附上邀請失敗時顯示原因', async () => {
  await show({ visibility: 'friends' })
  button('分享').click(); await settle()
  sent('POST')[0]!.reject(err('X', '邀請失敗')); await settle()
  expect(mounted!.el.querySelector('[role=alert]')!.textContent).toBe('邀請失敗')
})

it('品項表單版本衝突：重新載入保留使用者輸入、其餘換成最新值，再存用新版本', async () => {
  server = { wishlist: wl(), items: [item('a', { title: 'theirs', brand: 'new', updated_at: 'a2' })] }
  const p = reactive({ open: false, wishlistId: 'w1', item: item('a'), hasAddress: true, onSaved: vi.fn(), onReload: vi.fn(), onClose: vi.fn() })
  mounted = mount({ render: () => h(ItemSheet, p) }, {}, { CreatorSheet: Sheet, CreatorImageUploader: blank, UiIcon: blank })
  p.open = true; await settle()
  const field = (k: number) => mounted!.el.querySelectorAll<HTMLInputElement>('input:not([type=radio])')[k]!
  const submit = async () => { mounted!.el.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true })); await settle() }
  field(3).value = '7'; field(3).dispatchEvent(new Event('input')) // 單價
  await submit()
  expect(sent('PATCH')[0]!.body.expected_updated_at).toBe('a1')
  sent('PATCH')[0]!.reject(err('STALE_VERSION')); await settle()
  button('重新載入').click(); await settle()
  expect([field(0).value, field(3).value]).toEqual(['theirs', '7'])
  expect(p.onClose).not.toHaveBeenCalled()
  expect(mounted.el.textContent).toContain('你輸入的內容仍保留')
  await submit()
  expect(sent('PATCH')[1]!.body).toMatchObject({ title: 'theirs', brand: 'new', unit_price_amount: 7, expected_updated_at: 'a2' })
  const saved = item('a', { updated_at: 'a3' })
  sent('PATCH')[1]!.resolve(saved); await settle()
  expect(p.onSaved).toHaveBeenCalledWith(false, saved)
})
