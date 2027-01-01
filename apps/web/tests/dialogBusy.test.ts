// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { nextTick, onBeforeMount, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import CreatorSheet from '../app/components/creator/Sheet.vue'
import CreatorConfirm from '../app/components/creator/Confirm.vue'
import GuestDialog from '../app/components/guest/Dialog.vue'
import { mount } from './vueHarness'

let mounted: ReturnType<typeof mount> | undefined
beforeEach(() => { for (const [k, v] of Object.entries({ ref, watch, onMounted, onBeforeMount, onBeforeUnmount })) vi.stubGlobal(k, v) })
afterEach(() => { mounted?.unmount(); mounted = undefined; vi.unstubAllGlobals() })

const esc = (d: HTMLDialogElement) => { const e = new Event('cancel', { cancelable: true }); d.dispatchEvent(e); return e }
// 瀏覽器強制關閉：不經 cancel，直接關掉再發 close
const force = (d: HTMLDialogElement) => { d.removeAttribute('open'); d.dispatchEvent(new Event('close')) }

it('CreatorSheet：busy 時擋下 Esc，被強制關閉會重開且不 emit；不 busy 照常關閉', async () => {
  const onClose = vi.fn(), props = reactive({ open: false, busy: true, title: 't', onClose })
  mounted = mount(CreatorSheet, props)
  props.open = true; await nextTick()
  const d = mounted.el.querySelector('dialog')!
  expect(esc(d).defaultPrevented).toBe(true)
  force(d)
  expect(d.open).toBe(true)
  expect(onClose).not.toHaveBeenCalled()
  props.busy = false; await nextTick()
  expect(esc(d).defaultPrevented).toBe(false)
  force(d)
  expect(onClose).toHaveBeenCalledTimes(1)
})

it('CreatorConfirm：busy 傳給 Sheet 並停用取消鈕', async () => {
  const props = reactive({ open: true, busy: true, title: 't' })
  mounted = mount(CreatorConfirm, props, { CreatorSheet })
  expect([...mounted.el.querySelectorAll('button')].map(b => b.disabled)).toEqual([true, true])
  expect(esc(mounted.el.querySelector('dialog')!).defaultPrevented).toBe(true)
})

it('GuestDialog：busy 時 Esc、背景、強制關閉都不 emit', async () => {
  const onClose = vi.fn(), props = reactive({ labelledby: 'x', busy: true, onClose })
  mounted = mount(GuestDialog, props)
  const d = mounted.el.querySelector('dialog')!
  esc(d); d.click(); force(d)
  expect(d.open).toBe(true)
  expect(onClose).not.toHaveBeenCalled()
  props.busy = false; await nextTick()
  d.click()
  expect(onClose).toHaveBeenCalledTimes(1)
})
