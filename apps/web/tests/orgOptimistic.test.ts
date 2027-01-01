// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, defineComponent, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, Suspense, watch } from 'vue'
import Members from '../app/pages/orgs/[id]/members.vue'
import Apply from '../app/pages/org/apply.vue'
import OrgHome from '../app/pages/orgs/[id]/index.vue'
import Receipts from '../app/pages/orgs/[id]/sites/[wid]/receipts.vue'
import { editable } from '../app/utils/org'
import { input, mount, submit } from './vueHarness'

const api = vi.fn()
const user = ref<any>(null)
const role = ref('owner')
let mounted: ReturnType<typeof mount> | undefined
const stubs: Record<string, any> = Object.fromEntries(['NuxtLink', 'UiIcon', 'CreatorHeader', 'CreatorImageUploader', 'CreatorStatusBadge', 'CreatorQr'].map(n => [n, { render: () => null }]))
stubs.CreatorConfirm = defineComponent({ props: ['open'], emits: ['ok', 'close'], setup: (p, { emit }) => () => p.open ? h('button', { class: 'confirm-ok', onClick: () => emit('ok') }) : null })
stubs.CreatorReceiptSheet = defineComponent({ props: ['item'], emits: ['saved'], setup: (p, { emit }) => () => p.item ? h('button', { class: 'save-receipt', onClick: () => emit('saved') }) : null })
const settle = async () => { for (let i = 0; i < 200; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v?: any) => void, reject!: (e: Error) => void; const promise = new Promise<any>((a, b) => { resolve = a; reject = b }); return { promise, resolve, reject } }
const $ = <T = HTMLInputElement>(s: string) => mounted!.el.querySelector(s) as T
const btn = (text: string, root = 'body') => [...document.querySelector(root)!.querySelectorAll('button')].find(b => b.textContent!.trim() === text)!
const click = async (b: HTMLElement) => { b.click(); await settle() }
const show = async (c: any) => { mounted = mount({ render: () => h(Suspense, null, { default: () => h(c) }) }, {}, stubs, { $t: (k: string) => k }); await settle() }
let writes: { path: string, o: any, d: ReturnType<typeof deferred> }[]
const serve = (get: (path: string) => any) => api.mockImplementation((path: string, o?: any) => {
  if (!o?.method) return Promise.resolve(get(path))
  const d = deferred(); writes.push({ path, o, d }); return d.promise
})

beforeEach(() => {
  writes = []; role.value = 'owner'; user.value = { id: 'me', orgs: [{ id: 'o1', verification_status: 'draft', role: 'owner' }] }
  for (const [k, v] of Object.entries({
    computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch, editable,
    definePageMeta: () => {}, useHead: () => {}, useRoute: () => ({ params: { id: 'o1', wid: 'w1' }, query: {} }), useRouter: () => ({}),
    useApi: () => ({ api }), useAuth: () => ({ user, fetchMe: async () => { role.value = 'volunteer'; return user.value } }),
    useI18n: () => ({ t: (k: string) => k, locale: ref('zh-Hant') }),
    useOrgMode: () => ({ switchTo: () => {}, orgs: computed(() => [{ id: 'o1', role: role.value }]), current: ref('o1'), adopt: () => {} }),
    useCharityEnabled: async () => ref(false), errMsg: (e: any) => e.message, receiptPrefill: () => null,
    taipeiToday: () => '2027-01-01', nextSteps: () => [], staleSites: () => [], taxIdOk: () => true, ORG_TYPES: [], stepOf: () => 1, permitStepError: () => null,
  })) vi.stubGlobal(k, v)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); api.mockReset() })

const people = () => [{ user_id: 'me', display_name: 'me', role: 'owner' }, { user_id: 'u2', display_name: 'b', role: 'volunteer' }]
const invs = () => [{ id: 'i1', email: 'a@x', role: 'volunteer' }, { id: 'i2', email: 'b@x', role: 'volunteer' }]
const members = () => serve(p => p.endsWith('/invites') ? invs() : p.endsWith('/members') ? people() : { url: 'u' })
const select = (uid: string) => $<HTMLSelectElement>(`[data-testid=member-${uid}] select`)
const pick = async (uid: string, v: string) => { select(uid).value = v; select(uid).dispatchEvent(new Event('change')); await settle() }
const row = (uid: string) => $<HTMLElement>(`[data-testid=member-${uid}]`)

it('成員：改角色立即顯示，失敗只還原該成員並說明', async () => {
  members(); await show(Members)
  await pick('u2', 'coordinator')
  expect([select('u2').value, select('u2').disabled]).toEqual(['coordinator', false])
  writes[0]!.d.reject(new Error('LAST_OWNER')); await settle()
  expect(select('u2').value).toBe('volunteer')
  expect(row('u2').querySelector('[role=alert]')!.textContent).toBe('LAST_OWNER')
})

it('成員：停用立即反映並與啟用依序送出；停用失敗時該列顯示原因', async () => {
  members(); await show(Members)
  await click(btn('org.members.disable', '[data-testid=member-u2]'))
  await click($('.confirm-ok'))
  expect($('.confirm-ok')).toBeNull()
  expect(row('u2').textContent).toContain('org.members.disabled')
  await click(btn('org.members.enable', '[data-testid=member-u2]'))
  expect(writes).toHaveLength(1)
  writes[0]!.d.reject(new Error('no')); await settle()
  expect(writes[1]!.o.body).toEqual({ disabled: false })
  writes[1]!.d.resolve(); await settle()
  expect(row('u2').textContent).not.toContain('org.members.disabled')

  await click(btn('org.members.disable', '[data-testid=member-u2]'))
  await click($('.confirm-ok'))
  writes[2]!.d.reject(new Error('nope')); await settle()
  expect(row('u2').textContent).not.toContain('org.members.disabled')
  expect(row('u2').querySelector('[role=alert]')!.textContent).toBe('nope')
})

it('成員：改自己的角色等成功，之後不再抓邀請清單', async () => {
  members(); await show(Members)
  await pick('me', 'volunteer')
  expect(mounted!.el.textContent).toContain('org.members.pending')
  api.mockClear()
  writes[0]!.d.resolve(); await settle()
  expect(mounted!.el.textContent).not.toContain('org.members.pending')
  expect(api).not.toHaveBeenCalled()
})

it('成員：撤回邀請立即移除，重抓不帶回，失敗插回原位', async () => {
  members(); await show(Members)
  const emails = () => [...mounted!.el.querySelectorAll('li strong')].map(e => e.textContent).filter(x => x!.includes('@'))
  await click(btn('org.members.cancel'))
  expect(emails()).toEqual(['b@x'])
  await input(mounted!.el, '.m-form input[type=email]', 'c@x')
  await submit($<HTMLElement>('.m-form').parentElement!)
  writes[1]!.d.resolve({ url: 'u' }); await settle()
  expect(emails()).toEqual(['b@x'])
  writes[0]!.d.reject(new Error('boom')); await settle()
  expect(emails()).toEqual(['a@x', 'b@x'])
  expect(mounted!.el.textContent).toContain('boom')
})

const draft = () => ({ id: 'o1', verification_status: 'draft', legal_name: '', logo_url: 'x', documents: [{ id: 'd1', kind: 'registration', content_type: 'pdf', size_bytes: 1 }] })
const apply = () => serve(p => p.endsWith('/permits') ? [] : draft())
const lis = () => mounted!.el.querySelectorAll('.ap-s3 li').length

it('申請：刪文件立即移除、失敗插回；移除 Logo 失敗還原按鈕', async () => {
  apply(); await show(Apply)
  await click(btn('org.apply.remove'))
  expect(lis()).toBe(0)
  writes[0]!.d.reject(new Error('down')); await settle()
  expect(lis()).toBe(1)
  expect(mounted!.el.textContent).toContain('down')
  await click(btn('org.apply.logoRemove'))
  expect(btn('org.apply.logoRemove')).toBeUndefined()
  writes[1]!.d.reject(new Error('logo-down')); await settle()
  expect(btn('org.apply.logoRemove')).toBeDefined()
  expect(mounted!.el.textContent).toContain('logo-down')
})

it('申請：自動保存中「下一步」可按，等保存完成；失敗停在原地', async () => {
  user.value.orgs[0].verification_status = 'draft'
  serve(p => p.endsWith('/permits') ? [] : { ...draft(), display_name: 'd', org_type: 't', tax_id: '1', registration_no: 'r', authority: 'a' })
  await show(Apply)
  const name = $('.ap-sec input')
  name.value = 'n'; name.dispatchEvent(new Event('input')); await settle()
  name.dispatchEvent(new Event('blur')); await settle()
  const next = btn('org.apply.next')
  expect(next.disabled).toBe(false)
  await click(next)
  writes[0]!.d.reject(new Error('down')); await settle()
  writes[1]!.d.reject(new Error('down')); await settle() // 按下一步時再試一次
  expect(mounted!.el.textContent).toContain('down')
  expect($('.ap-sec').style.display).toBe('')
  await click(btn('org.apply.next'))
  writes[2]!.d.resolve(); await settle()
  expect($('.ap-sec').style.display).toBe('none')
})

it('申請：建草稿後 Logo 掛失敗，再按下一步會重試', async () => {
  user.value = { id: 'me', orgs: [] }
  stubs.CreatorImageUploader = defineComponent({ emits: ['update:modelValue'], setup: (_, { emit }) => () => h('button', { class: 'up', onClick: () => emit('update:modelValue', 'k1') }) })
  apply(); await show(Apply)
  for (const el of mounted!.el.querySelectorAll<HTMLInputElement>('.ap-sec input, .ap-sec select')) {
    if (el.tagName === 'SELECT') continue
    el.value = 'v'; el.dispatchEvent(new Event('input'))
  }
  await click($('.up'))
  // org_type 是空選單（ORG_TYPES 被 stub），直接觸發按鈕前補上選項
  const sel = $<HTMLSelectElement>('.ap-sec select')
  sel.append(Object.assign(document.createElement('option'), { value: 't' })); sel.value = 't'; sel.dispatchEvent(new Event('change')); await settle()
  await click(btn('org.apply.next'))
  writes[0]!.d.resolve(draft()); await settle()
  writes[1]!.d.reject(new Error('logo-down')); await settle()
  expect($('.ap-sec').style.display).toBe('')
  expect(mounted!.el.textContent).toContain('logo-down')
  await click(btn('org.apply.next'))
  // 草稿回傳值與表單不同的欄位會先補存
  for (let i = 2; writes[i] && writes[i]!.o.body.logo_key === undefined; i++) { writes[i]!.d.resolve(); await settle() }
  expect(writes.at(-1)!.o.body).toEqual({ logo_key: 'k1' })
  stubs.CreatorImageUploader = { render: () => null }
})

it('組織後台：移除 Logo 立即反映、失敗還原；清空選填欄位送出空字串、清空必填欄位還原', async () => {
  role.value = 'owner'
  serve(p => p === '/orgs/o1' ? { id: 'o1', verification_status: 'verified', logo_url: 'x', website: 'w', contact_name: 'c' } : [])
  await show(OrgHome)
  await click(btn('org.apply.logoRemove'))
  expect(btn('org.apply.logoRemove')).toBeUndefined()
  writes[0]!.d.reject(new Error('down')); await settle()
  expect(btn('org.apply.logoRemove')).toBeDefined()
  expect(mounted!.el.textContent).toContain('down')

  const save = async () => { await submit($<HTMLElement>('.oh-prof').parentElement!); await settle() }
  await input(mounted!.el, '[name=contact_name]', '')
  await save()
  expect(writes).toHaveLength(1) // 只清必填：不送請求
  expect($('[name=contact_name]').value).toBe('c')
  expect(mounted!.el.textContent).not.toContain('org.console.profileSaved')
  expect(mounted!.el.textContent).toContain('errors.fields.REQUIRED')

  await input(mounted!.el, '[name=website]', '')
  await save()
  expect(writes[1]!.o.body).toEqual({ website: '' })
  writes[1]!.d.resolve({ id: 'o1', verification_status: 'verified', website: null, contact_name: 'c' }); await settle()
  expect($('[name=website]').value).toBe('')
  expect(mounted!.el.textContent).toContain('org.console.profileSaved')
  expect(mounted!.el.textContent).not.toContain('errors.fields.REQUIRED')
})

it('實收：登記後重抓失敗顯示錯誤與重試，成功後清掉', async () => {
  let fail = false
  api.mockImplementation(() => fail ? Promise.reject(new Error('down')) : Promise.resolve({ site: { org_status: 'verified' }, items: [{ item_id: 'x', total: 0 }] }))
  await show(Receipts)
  await click(btn('org.relief.receiptBtn'))
  fail = true
  await click($('.save-receipt'))
  expect(mounted!.el.textContent).toContain('down')
  expect(btn('org.relief.receiptBtn').disabled).toBe(true)
  fail = false
  await click(btn('lists.common.retry'))
  expect(mounted!.el.textContent).not.toContain('down')
})
