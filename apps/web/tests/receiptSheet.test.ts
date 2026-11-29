// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick, reactive, ref, watch } from 'vue'
import ReceiptSheet from '../app/components/creator/ReceiptSheet.vue'
import { input, mount, submit, flush } from './vueHarness'

const api = vi.fn()
const UUID = '0b9a7c1e-5d3f-4a2b-8c6d-1e2f3a4b5c6d'
// 只留開關與內容：<dialog> 的 showModal 不在這裡測
const CreatorSheet = defineComponent({ props: { open: Boolean }, setup: (_, { slots }) => () => h('div', _.open ? slots.default?.() : []) })
const CreatorConfirm = defineComponent({ props: { open: Boolean }, setup: () => () => null })
const item = { id: 'i1', title: '瓶裝水', funding_mode: 'quantity', qty_needed: 10, total: 0, entries: [] }
let mounted: ReturnType<typeof mount> | undefined
let n = 0

beforeEach(() => {
  n = 0
  vi.stubGlobal('crypto', { randomUUID: () => `key-${++n}` })
  for (const [name, value] of Object.entries({ ref, reactive, watch, useI18n: () => ({ t: (k: string) => k }), useApi: () => ({ api }), errMsg: (e: any) => e.detail, fmtTime: () => '' })) vi.stubGlobal(name, value)
})
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals(); vi.resetAllMocks() })

function open(props: Record<string, any> = {}) {
  mounted = mount(ReceiptSheet, { org: 'o1', item, ...props }, { CreatorSheet, CreatorConfirm })
  return mounted.el
}

it('帶入預填的認領編號與數量', () => {
  const el = open({ prefill: { claimId: UUID, qty: 3 } })
  expect(el.querySelector<HTMLInputElement>('[name=claim_id]')!.value).toBe(UUID)
  expect(el.querySelector<HTMLInputElement>('[name=qty]')!.value).toBe('3')
})

it('認領編號格式錯誤時不送出', async () => {
  const el = open()
  await input(el, '[name=claim_id]', 'abc')
  await submit(el)
  expect(api).not.toHaveBeenCalled()
  expect(el.textContent).toContain('org.relief.receiptClaimInvalid')
})

it('非網路錯誤失敗後 Idempotency-Key 換新，網路錯誤則沿用', async () => {
  const el = open()
  api.mockRejectedValueOnce({ code: 'NETWORK', detail: 'x' }).mockRejectedValueOnce({ code: 'BAD', detail: 'y' }).mockResolvedValueOnce({})
  const keys = () => api.mock.calls.map(c => c[1].headers['Idempotency-Key'])
  await submit(el); await flush()
  await submit(el); await flush()
  await submit(el); await flush(); await nextTick()
  expect(keys()).toEqual(['key-1', 'key-1', 'key-2'])
  expect(api.mock.calls[2]![0]).toBe('/orgs/o1/receipts')
  expect(api.mock.calls[2]![1].body).toMatchObject({ item_id: 'i1', qty: 1 })
})
