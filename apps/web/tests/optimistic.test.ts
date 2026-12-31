import { expect, it, vi } from 'vitest'
import { optimisticPending, optimisticSet } from '../app/utils/optimistic'

const deferred = () => { let resolve!: (v?: any) => void, reject!: (e: Error) => void; const promise = new Promise<any>((a, b) => { resolve = a; reject = b }); return { promise, resolve, reject } }
const tick = () => new Promise<void>(r => queueMicrotask(r))
function setup() {
  const seen: boolean[] = [], calls: ReturnType<typeof deferred>[] = []
  const send = vi.fn((_: boolean) => { const d = deferred(); calls.push(d); return d.promise })
  const go = (prev: boolean, next: boolean, key = 'k') => optimisticSet(key, prev, next, v => seen.push(v), send)
  return { seen, calls, send, go }
}

it('立即套用，成功回傳 send 的結果並清掉狀態', async () => {
  const { seen, calls, go } = setup()
  const p = go(false, true)
  expect(seen).toEqual([true])
  expect(optimisticPending('k')).toBe(true)
  await tick(); calls[0]!.resolve('ok')
  await expect(p).resolves.toBe('ok')
  expect(seen).toEqual([true])
  expect(optimisticPending('k')).toBe(false)
})

it('失敗還原並丟出錯誤', async () => {
  const { seen, calls, go } = setup()
  const p = go(false, true)
  await tick(); calls[0]!.reject(new Error('x'))
  await expect(p).rejects.toThrow('x')
  expect(seen).toEqual([true, false])
  expect(optimisticPending('k')).toBe(false)
})

it('連點只送最新值且不並行', async () => {
  const { calls, send, go } = setup()
  const p1 = go(false, true)
  await tick()
  const p2 = go(true, false), p3 = go(false, true)
  await tick()
  expect(send).toHaveBeenCalledTimes(1)
  calls[0]!.resolve(1); await p1
  await expect(p2).resolves.toBeUndefined()
  await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(2))
  expect(send).toHaveBeenLastCalledWith(true)
  calls[1]!.resolve(2); await expect(p3).resolves.toBe(2)
})

it('第一次失敗但已有更新的一次：不還原、不丟錯', async () => {
  const { seen, calls, go } = setup()
  const p1 = go(false, true)
  await tick()
  const p2 = go(true, false)
  calls[0]!.reject(new Error('x'))
  await expect(p1).resolves.toBeUndefined()
  expect(seen).toEqual([true, false])
  await vi.waitFor(() => expect(calls).toHaveLength(2))
  calls[1]!.resolve(); await p2
  expect(seen).toEqual([true, false])
})

it('兩次都失敗：還原到伺服器確認值', async () => {
  const { seen, calls, go } = setup()
  const p1 = go(false, true)
  await tick()
  const p2 = go(true, false)
  calls[0]!.reject(new Error('a')); await p1
  await vi.waitFor(() => expect(calls).toHaveLength(2))
  calls[1]!.reject(new Error('b'))
  await expect(p2).rejects.toThrow('b')
  expect(seen.at(-1)).toBe(false)
})

it('前一次成功後才失敗：還原到那次送出的值', async () => {
  const { seen, calls, go } = setup()
  const p1 = go(false, true)
  await tick()
  const p2 = go(true, false)
  calls[0]!.resolve(); await p1
  await vi.waitFor(() => expect(calls).toHaveLength(2))
  calls[1]!.reject(new Error('x'))
  await expect(p2).rejects.toThrow()
  expect(seen.at(-1)).toBe(true)
})

it('不同 key 互不影響', async () => {
  const { calls, send, go } = setup()
  const a = go(false, true, 'p:a'), b = go(false, true, 'p:b')
  await tick()
  expect(send).toHaveBeenCalledTimes(2)
  calls[0]!.resolve(); await a
  expect(optimisticPending('p:a')).toBe(false)
  expect(optimisticPending('p:')).toBe(true)
  calls[1]!.resolve(); await b
  expect(optimisticPending('p:')).toBe(false)
})
