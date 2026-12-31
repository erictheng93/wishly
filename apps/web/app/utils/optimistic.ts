// 樂觀更新：畫面先改、同一 key 的請求依序送出且只送最新值
interface State { base: unknown; seq: number; tail: Promise<unknown> }
const states = new Map<string, State>()

export async function optimisticSet<V, R = any>(key: string, prev: V, next: V, set: (v: V) => void, send: (v: V) => Promise<R>): Promise<R | undefined> {
  let s = states.get(key)
  if (!s) states.set(key, s = { base: prev, seq: 0, tail: Promise.resolve() })
  const mine = ++s.seq
  set(next)
  const run = s.tail.then(async () => {
    if (mine !== s.seq) return undefined
    try {
      const r = await send(next)
      s.base = next // base＝伺服器最後確認的值，失敗時還原到這裡
      return r
    } catch (e) {
      if (mine !== s.seq) return undefined // 有更新的一次，結果由它負責
      set(s.base as V)
      throw e
    }
  })
  s.tail = run.catch(() => {})
  try { return await run } finally { if (mine === s.seq) states.delete(key) }
}

export const optimisticPending = (prefix: string): boolean => [...states.keys()].some(k => k.startsWith(prefix))
