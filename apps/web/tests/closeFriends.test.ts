import { beforeEach, expect, it, vi } from 'vitest'
import { useCloseFriends } from '../app/composables/useCloseFriends'

const api = vi.fn()
beforeEach(() => {
  const st = new Map<string, any>()
  vi.stubGlobal('useState', (k: string, init: () => any) => { if (!st.has(k)) st.set(k, { value: init() }); return st.get(k) })
  vi.stubGlobal('useApi', () => ({ api }))
  api.mockReset()
})

it('toggle on PUTs and adds, off DELETEs and removes', async () => {
  api.mockResolvedValue(undefined)
  const c = useCloseFriends()
  await c.toggle('u1', true)
  expect(api).toHaveBeenCalledWith('/me/close-friends/u1', { method: 'PUT' })
  expect(c.ids.value.has('u1')).toBe(true)
  await c.toggle('u1', false)
  expect(api).toHaveBeenLastCalledWith('/me/close-friends/u1', { method: 'DELETE' })
  expect(c.ids.value.has('u1')).toBe(false)
})

it('restores ids on failure', async () => {
  const c = useCloseFriends()
  api.mockRejectedValueOnce(new Error('x'))
  await expect(c.toggle('u1', true)).rejects.toThrow()
  expect(c.ids.value.has('u1')).toBe(false)
})

it('load fills list and ids', async () => {
  api.mockResolvedValue({ users: [{ id: 'a' }, { id: 'b' }] })
  const c = useCloseFriends()
  await c.load()
  expect([...c.ids.value]).toEqual(['a', 'b'])
})

it('failure only reverts its own id, keeping other toggles', async () => {
  const c = useCloseFriends()
  c.ids.value = new Set()
  let fail!: (e: Error) => void
  api.mockImplementationOnce(() => new Promise((_, rej) => { fail = rej }))
  api.mockResolvedValueOnce(undefined)
  const p1 = c.toggle('a', true).catch(() => {})
  await c.toggle('b', true)
  fail(new Error('x')); await p1
  expect([...c.ids.value]).toEqual(['b'])
})

it('load 飛行中的切換不被舊回應蓋掉，其他 id 照回應', async () => {
  const c = useCloseFriends()
  let reply!: (v: any) => void
  api.mockImplementationOnce(() => new Promise((r) => { reply = r }))
  api.mockResolvedValue(undefined)
  const loading = c.load()
  await c.toggle('new', true)
  reply({ users: [{ id: 'old' }] }); await loading
  expect([...c.ids.value].sort()).toEqual(['new', 'old'])
})

it('load 開始前仍在送的切換也保留', async () => {
  const c = useCloseFriends()
  c.ids.value = new Set(['x'])
  let done!: () => void
  api.mockImplementationOnce(() => new Promise<void>((r) => { done = r }))
  const p = c.toggle('x', false)
  await Promise.resolve() // 讓 DELETE 先送出
  api.mockResolvedValueOnce({ users: [{ id: 'x' }] })
  await c.load()
  expect(c.ids.value.has('x')).toBe(false)
  done(); await p
})
