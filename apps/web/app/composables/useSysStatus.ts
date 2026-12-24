// 全站系統狀態（高負載預警橫幅）：API 暫時不可用就記下，Retry-After 到期自動消失；唯讀維護另由 /public/status 預先得知
export type SysStatus = { kind: 'busy' | 'readOnly', until: number } | null
export const useSysStatus = () => useState<SysStatus>('sys-status', () => null)

// 503 是後端自己回的；502/504/52x/530 是 Cloudflare 在源站當掉、逾時或 Tunnel 斷線時產生的（SSR 讀得到）
const DOWN = new Set([502, 503, 504, 520, 521, 522, 523, 524, 525, 526, 527, 530])

// status 0 = 連不到：瀏覽器讀不到 Cloudflare 錯誤頁（沒有 CORS 標頭）也會是 0；使用者自己離線時不算
export function noteUnavailable(status: number, code?: string, retryAfter?: number) {
  if (!DOWN.has(status) && !(status === 0 && globalThis.navigator?.onLine !== false)) return
  useSysStatus().value = { kind: code === 'READ_ONLY_MODE' ? 'readOnly' : 'busy', until: Date.now() + (retryAfter || 30) * 1000 }
}

// GET /public/status 共用一個 promise（橫幅、useOrgsEnabled、useTopupMethods 同頁各抓一次太浪費）；3 秒內重複呼叫共用，之後重抓（橫幅的唯讀複查要拿新值）
type PubStatus = { read_only: boolean, orgs_enabled?: boolean, charity_lists_enabled?: boolean, topup_methods?: string[], notices?: SysNotice[] }
let statusP: Promise<PubStatus> | null = null
export function fetchPublicStatus(apiBase: string) {
  // SSR 不共用：模組層快取跨請求，而 Cloudflare Workers 在回應結束後不會再跑清除的 setTimeout，isolate 會一直沿用第一次（可能失敗）的結果
  if (import.meta.server) return $fetch<PubStatus>(`${apiBase}/api/v1/public/status`)
  if (!statusP) {
    const p = $fetch<PubStatus>(`${apiBase}/api/v1/public/status`)
    statusP = p
    const clear = () => setTimeout(() => { if (statusP === p) statusP = null }, 3000)
    p.then(clear, clear)
  }
  return statusP
}
