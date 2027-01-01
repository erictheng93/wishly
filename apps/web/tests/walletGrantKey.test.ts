// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick, onMounted, reactive, ref, watch } from 'vue'
import Wallets from '../app/pages/admin/wallets.vue'
import { input, mount, submit } from './vueHarness'

const api = vi.fn()
const Sheet = defineComponent({ props: { open: Boolean }, setup: (p, { slots }) => () => h('div', p.open ? slots.default?.() : []) })
const Confirm = defineComponent({ props: { open: Boolean }, emits: ['ok'], setup: (p, { emit }) => () => p.open ? h('button', { 'data-ok': '', onClick: () => emit('ok') }) : null })
const None = defineComponent({ setup: () => () => null })
let mounted: ReturnType<typeof mount> | undefined
let n = 0
beforeEach(() => {
  n = 0
  vi.stubGlobal('crypto', { randomUUID: () => `key-${++n}` })
  for (const [k, v] of Object.entries({ ref, reactive, watch, onMounted, definePageMeta: () => {}, useHead: () => {}, useI18n: () => ({ t: (s: string) => s }), useApi: () => ({ api }), errMsg: (e: any) => e.code, fmtPts: String, grantError: () => '', normWalletRow: (r: any) => r })) vi.stubGlobal(k, v)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); vi.resetAllMocks() })
const tick = async () => { for (let i = 0; i < 5; i++) await nextTick() }

it('結果不明時關掉重開沿用同一把 key；換人、衝突、成功後換新', async () => {
  const results: any[] = [
    { code: 'NETWORK', status: 0 }, { code: 'RATE_LIMITED', status: 429 }, { code: 'X', status: 502 }, { code: 'IDEMPOTENCY_CONFLICT', status: 409 }, 'ok', 'ok',
  ]
  api.mockImplementation((path: string) => {
    if (path === '/admin/wallets') return Promise.resolve({ data: ['a', 'b'].map(id => ({ user_id: id, display_name: id, balance: 0 })), next_cursor: null })
    const r = results.shift()
    return r === 'ok' ? Promise.resolve({ wallet: { balance: 1 } }) : Promise.reject(r)
  })
  mounted = mount(Wallets, {}, { CreatorSheet: Sheet, CreatorConfirm: Confirm, CreatorHeader: None }, { fmtPts: String })
  await tick()
  const el = mounted.el
  const grant = async (user: number) => {
    el.querySelectorAll<HTMLButtonElement>('article .c-btn.primary')[user]!.click(); await nextTick()
    await input(el, 'input[type=number]', '5')
    await input(el, 'input[maxlength="200"]', 'r')
    const forms = el.querySelectorAll('form')
    await submit(forms[forms.length - 1]!.parentElement!)
    el.querySelector<HTMLButtonElement>('[data-ok]')!.click(); await tick()
  }
  await grant(0) // 斷線
  await grant(0) // 429
  await grant(0) // 5xx
  await grant(0) // 衝突
  expect(el.textContent).toContain('admin.wallets.checkFirst')
  await grant(0) // 成功
  await grant(1) // 換人
  const keys = api.mock.calls.filter(c => c[0] === '/admin/wallets/grants').map(c => c[1].headers['Idempotency-Key'])
  expect(keys).toEqual(['key-1', 'key-1', 'key-1', 'key-1', 'key-2', 'key-3'])
})
