// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { computed, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, Suspense, watch } from 'vue'
import Settings from '../app/pages/settings.vue'
import Apply from '../app/pages/org/apply.vue'
import OrgHome from '../app/pages/orgs/[id]/index.vue'
import { editable } from '../app/utils/org'
import { input, mount, submit } from './vueHarness'

const api = vi.fn()
const user = ref<any>(null)
let mounted: ReturnType<typeof mount> | undefined
const stubs = Object.fromEntries(['NuxtLink', 'UiIcon', 'SupportLink', 'CreatorHeader', 'CreatorSheet', 'CreatorConfirm', 'CreatorReauth', 'CreatorOtpInput', 'CreatorPasswordField', 'CreatorPushToggle', 'CreatorImageUploader', 'CreatorStatusBadge', 'CreatorProfileAppearanceCard', 'CreatorProfileGiftPrefsCard', 'CreatorProfileDatesCard', 'CreatorProfilePrivateInfoCard', 'CreatorProfileCloseFriendsCard'].map(n => [n, { render: () => null }]))
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); await nextTick() }
const deferred = () => { let resolve!: (v?: any) => void, reject!: (e: Error) => void; const promise = new Promise<any>((a, b) => { resolve = a; reject = b }); return { promise, resolve, reject } }
const $ = <T = HTMLInputElement>(s: string) => mounted!.el.querySelector(s) as T
const show = async (c: any) => { mounted = mount({ render: () => h(Suspense, null, { default: () => h(c) }) }, {}, stubs, { profilePath: () => '/u/x' }); await settle() }

beforeEach(() => {
  user.value = null
  for (const [k, v] of Object.entries({
    computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch, editable,
    definePageMeta: () => {}, useHead: () => {}, useRoute: () => ({ params: { id: 'o1' }, query: {} }),
    useApi: () => ({ api }), useAuth: () => ({ user, fetchMe: async () => user.value, fetchMeFresh: async () => user.value, logout: () => {}, logoutFailed: ref(false), oauth: () => {} }),
    useI18n: () => ({ t: (k: string) => k, locale: ref('zh-Hant'), locales: ref([{ code: 'zh-Hant', name: 'zh' }, { code: 'en', name: 'en' }]) }),
    useOrgMode: () => ({ switchTo: () => {}, orgs: ref([{ id: 'o1', role: 'owner' }]), current: ref('o1'), adopt: () => {} }), useCharityEnabled: async () => ref(false),
    useOnboarding: () => ({ refresh: () => {} }),
    errMsg: (e: any) => e.message, apiErrMsg: (e: any) => e.message, intlLocale: () => 'zh-TW', apiLocale: (c: string) => (c === 'zh-Hant' ? 'zh-TW' : c), daysInMonth: () => 31, isValidHandle: () => true, siteOrigin: () => '', toBirthday: () => null,
    taipeiToday: () => '2027-01-01', nextSteps: () => [], staleSites: () => [], taxIdOk: () => true, ORG_TYPES: [], stepOf: () => 1,
  })) vi.stubGlobal(k, v)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); api.mockReset() })

it('設定頁：通知開關各自送出、失敗彈回並顯示錯誤，語言選單不先彈回', async () => {
  user.value = { id: 'u1', display_name: 'a', identities: [], notification_prefs: {}, locale: 'zh-TW' }
  const sends: ReturnType<typeof deferred>[] = []
  api.mockImplementation((path: string, o?: any) => {
    if (path === '/me' && o?.method === 'PATCH') { const d = deferred(); sends.push(d); return d.promise }
    return Promise.resolve({ data: [], users: [] })
  })
  await show(Settings)
  const [inbox, email] = ['inbox', 'email'].map((_, i) => mounted!.el.querySelectorAll<HTMLInputElement>('[aria-labelledby="nt-gifts"] input')[i]!)
  const flip = async (box: HTMLInputElement) => { box.checked = !box.checked; box.dispatchEvent(new Event('change')); await settle() }
  await flip(inbox!); await flip(email!)
  expect([inbox!.checked, email!.checked, inbox!.disabled]).toEqual([false, false, false])
  expect(api).toHaveBeenCalledWith('/me', { method: 'PATCH', body: { notification_prefs: { email_gifts: false } } })
  sends[1]!.resolve({ notification_prefs: {} }) // 舊的整份回應不可蓋掉另一個進行中的開關
  await settle()
  expect([inbox!.checked, email!.checked]).toEqual([false, false])
  sends[0]!.reject(new Error('boom')); await settle()
  expect([inbox!.checked, email!.checked]).toEqual([true, false])
  expect(mounted!.el.textContent).toContain('boom')

  const lang = mounted!.el.querySelector<HTMLSelectElement>('.st-notify select')!
  lang.value = 'en'; lang.dispatchEvent(new Event('change')); await settle()
  expect(lang.value).toBe('en')
  sends[2]!.reject(new Error('nope')); await settle()
  expect(lang.value).toBe('zh-TW')
})

it('組織申請：等待中新打的字仍會在下次 blur 送出，重載不蓋掉', async () => {
  user.value = { orgs: [{ id: 'o1', verification_status: 'draft', role: 'owner' }] }
  const first = deferred()
  api.mockImplementation((path: string, o?: any) => {
    if (o?.method === 'PATCH') return o.body.legal_name === 'ab' ? first.promise : o.body.logo_key === null ? Promise.resolve() : Promise.reject(new Error('down'))
    return Promise.resolve(path.endsWith('/permits') ? [] : { id: 'o1', verification_status: 'draft', legal_name: '', logo_url: 'x' })
  })
  await show(Apply)
  const name = $('.ap-sec input')
  const type = async (v: string) => { name.value = v; name.dispatchEvent(new Event('input')); await settle() }
  const blur = async () => { name.dispatchEvent(new Event('blur')); await settle() }
  await type('ab'); await blur()
  await type('abc'); first.resolve(); await settle()
  await blur()
  expect(api).toHaveBeenCalledWith('/orgs/o1', { method: 'PATCH', body: { legal_name: 'abc' } })
  ;[...mounted!.el.querySelectorAll('button')].find(b => b.textContent === 'org.apply.logoRemove' || b.textContent === '移除 Logo')!.click()
  await settle()
  expect(name.value).toBe('abc')
})

it('組織後台：儲存簡介等待中新打的字不被回應蓋掉', async () => {
  const patch = deferred()
  const org = { id: 'o1', verification_status: 'verified', website: '', intro: '' }
  api.mockImplementation((path: string, o?: any) => (o?.method === 'PATCH' ? patch.promise : Promise.resolve(path === '/orgs/o1' ? org : [])))
  await show(OrgHome)
  await input(mounted!.el, '[name=intro]', 'old')
  await submit($<HTMLElement>('.oh-prof').parentElement!)
  await input(mounted!.el, '[name=website]', 'typed')
  patch.resolve({ ...org, intro: 'old' }); await settle()
  expect([$('[name=website]').value, $('[name=intro]').value]).toEqual(['typed', 'old'])
})

it('設定頁：解除封鎖立刻移除該列，失敗插回；另一列不受影響', async () => {
  user.value = { id: 'u1', display_name: 'a', identities: [] }
  const del = deferred()
  api.mockImplementation((path: string, o?: any) => o?.method === 'DELETE' ? del.promise : Promise.resolve(path === '/me/blocks' ? { users: [{ id: 'b1', display_name: 'X' }, { id: 'b2', display_name: 'Y' }] } : { data: [], users: [] }))
  await show(Settings)
  const rows = () => [...mounted!.el.querySelectorAll<HTMLButtonElement>('[aria-labelledby="blocks-title"] li button')]
  rows()[0]!.click(); await settle()
  expect(rows().map(b => b.disabled)).toEqual([false])
  del.reject(new Error('boom')); await settle()
  expect(rows()).toHaveLength(2)
  expect(mounted!.el.textContent).toContain('boom')
})
