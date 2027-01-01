import { pickToast } from '../utils/inboxStream'
// 模組層級：鈴鐺、通知頁、串流各自呼叫 useInbox()，進行中的已讀寫入要彼此看得到
const writing = new Set<Promise<unknown>>()
let writes = 0
// 站內通知：未讀數、最新 5 筆、toast。由 plugins/inbox.client.ts 的串流驅動 refresh()；
// 失敗保留前值。noRedirect：未登入或 401 都不能把頁面導去登入。version 每次更新遞增，通知頁據此重抓。
export function useInbox() {
  const unread = useState<number>('inbox-unread', () => 0)
  const latest = useState<any[]>('inbox-latest', () => [])
  const items = useState<any[]>('inbox-items', () => []) // 通知頁清單；放共用狀態，鈴鐺的已讀才會反映上去
  const version = useState<number>('inbox-version', () => 0)
  const toast = useState<any>('inbox-toast', () => null)
  const seen = useState<{ top: string | null, unread: number } | null>('inbox-seen', () => null)
  const gen = useState<number>('inbox-gen', () => 0) // reset() 遞增；refresh 進行中遇到 reset 就丟棄回應
  const { api } = useApi()
  let busy = false, again = false
  // 已讀寫入前或途中發出的 GET 可能是舊的：等寫入完成才抓，途中又有寫入就丟棄重抓
  // shortcut: POST 沒有逾時，卡住時 GET 會跟著等到瀏覽器放棄；若實際發生再幫寫入加 timeout
  async function fresh<T>(get: () => Promise<T>, live: () => boolean): Promise<T | undefined> {
    while (live()) {
      if (writing.size) { await Promise.allSettled([...writing]); continue }
      const s = writes
      const r = await get()
      if (s === writes) return live() ? r : undefined
    }
  }
  // 同時間只抓一次，期間又有訊號就結束後再抓一次：一連串訊號不會變成一連串請求，回應也不會亂序
  async function refresh() {
    if (busy) { again = true; return }
    busy = true
    const g = gen.value
    try {
      const r: any = await fresh(() => api('/me/notifications', { query: { limit: 5 }, noRedirect: true }), () => g === gen.value)
      if (!r) { busy = false; again = false; return }
      toast.value = pickToast(seen.value, r.items, r.unread) ?? toast.value
      seen.value = { top: r.items[0]?.id ?? null, unread: r.unread }
      latest.value = r.items; unread.value = r.unread; version.value++
    } catch {}
    busy = false
    if (again) { again = false; return refresh() }
  }
  function write(path: string) {
    writes++
    const p: Promise<unknown> = api(path, { method: 'POST' }).finally(() => writing.delete(p))
    writing.add(p)
    return p
  }
  // 重抓會換掉物件，一律依 id 找目前的列
  const mark = (ids: string[], at: string | null) => { for (const n of [...latest.value, ...items.value]) if (ids.includes(n.id)) n.read_at = at }
  async function readOne(n: any) {
    if (n.read_at) return
    const g = gen.value, at = new Date().toISOString()
    n.read_at = at; mark([n.id], at); unread.value = Math.max(0, unread.value - 1)
    try { await write(`/me/notifications/${n.id}/read`) } catch {
      // 使用者多半已導頁，還原未讀即可；再向伺服器對帳（例如同時按了全部已讀）
      if (g !== gen.value) return
      mark([n.id], null); unread.value++
      void refresh()
    }
  }
  async function readAll() {
    const g = gen.value, at = new Date().toISOString(), cleared = unread.value
    const ids = [...latest.value, ...items.value].filter(n => !n.read_at).map(n => n.id)
    mark(ids, at); unread.value = 0
    try { await write('/me/notifications/read-all') } catch (e) {
      if (g === gen.value) { mark(ids, null); unread.value += cleared; void refresh() }
      throw e
    }
  }
  const reset = () => { gen.value++; unread.value = 0; latest.value = []; items.value = []; toast.value = null; seen.value = null }
  return { unread, latest, items, version, toast, fresh, refresh, readOne, readAll, reset }
}
