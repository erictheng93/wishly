// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { nextTick, onBeforeUnmount, ref, shallowRef } from 'vue'
import ImageUploader from '../app/components/creator/ImageUploader.vue'
import { mount } from './vueHarness'

beforeEach(() => { for (const [k, v] of Object.entries({ ref, shallowRef, onBeforeUnmount, useI18n: () => ({ t: (s: string) => s }), useApi: () => ({ api: () => new Promise(() => {}) }), createImageBitmap: () => Promise.reject(new Error('x')) })) vi.stubGlobal(k, v) })
afterEach(() => vi.unstubAllGlobals())

it('上傳中卸載會送出 busy=false', async () => {
  const onBusy = vi.fn()
  const m = mount(ImageUploader, { purpose: 'item', onBusy })
  const field = m.el.querySelector<HTMLInputElement>('input[type=file]')!
  Object.defineProperty(field, 'files', { value: [new File(['a'], 'a.png', { type: 'image/png' })] })
  field.dispatchEvent(new Event('change')); await nextTick()
  expect(onBusy.mock.calls).toEqual([[true]])
  m.unmount()
  expect(onBusy.mock.calls).toEqual([[true], [false]])
})
