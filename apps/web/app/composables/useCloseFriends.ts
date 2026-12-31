import { optimisticPending, optimisticSet } from '../utils/optimistic'

// 每個 id 最後一次切換的版本號，供 load() 判斷哪些本地狀態比回應新
const touched = new Map<string, number>()
let version = 0
const key = (id: string) => `close-friends:${id}`
// 摯友名單（帳號層級）；friends.vue 與設定頁卡片共用同一份狀態
export function useCloseFriends() {
  const { api } = useApi()
  const ids = useState<Set<string>>('close-friends-ids', () => new Set())
  const list = useState<any[]>('close-friends-list', () => [])
  async function load() {
    const since = version
    const pending = [...touched.keys()].filter(id => optimisticPending(key(id)))
    const users = (await api('/me/close-friends')).users ?? []
    list.value = users
    const next = new Set<string>(users.map((u: any) => u.id))
    // 這次回應可能沒反映載入前仍在送、或載入期間發生的切換，這些 id 保留本地狀態
    for (const [id, at] of touched) {
      if (at > since || pending.includes(id)) ids.value.has(id) ? next.add(id) : next.delete(id)
    }
    ids.value = next
  }
  // 樂觀更新，失敗還原並把錯誤丟給呼叫端
  async function toggle(id: string, on: boolean) {
    touched.set(id, ++version)
    await optimisticSet(key(id), ids.value.has(id), on,
      (v) => { const s = new Set(ids.value); v ? s.add(id) : s.delete(id); ids.value = s },
      v => api(`/me/close-friends/${id}`, { method: v ? 'PUT' : 'DELETE' }))
  }
  return { ids, list, load, toggle }
}
