import { stripLocale } from '~/utils/localized'
// 新手導覽（D66）：建立清單 → 加品項 → 發佈（受捐人）→ 個人資料 → 捐助（捐助人）。
// 步驟完成與否由後端從資料推導（GET /me/onboarding）；這裡只決定「目前步驟要帶去哪、在哪一頁顯示提示」
export type TourStep = 'wishlist' | 'item' | 'publish' | 'profile' | 'give'
export interface TourState { done: boolean; current: TourStep | null; wishlist_id: string | null; steps: { key: TourStep; done: boolean }[] }

export const TOUR_STEPS: TourStep[] = ['wishlist', 'item', 'publish', 'profile', 'give']

/** 目前步驟要去的頁面；加品項 / 發佈帶到後端挑的清單，沒有可用的清單就去建一份 */
export function tourTarget(step: TourStep | null, wishlistId?: string | null): string {
  switch (step) {
    case 'profile': return '/welcome'
    case 'wishlist': return '/lists/new'
    case 'item': case 'publish': return wishlistId ? `/lists/${wishlistId}/edit` : '/lists/new'
    case 'give': return '/explore'
    default: return '/welcome'
  }
}

/** 是否已在該步驟要操作的頁面（顯示「怎麼做」而非「前往」）；捐助在探索頁與任何分享頁都算 */
export function onTourPage(step: TourStep | null, path: string, wishlistId?: string | null): boolean {
  path = stripLocale(path) // 公開頁可能帶語系前綴（utils/localized.ts）
  if (step === 'give') return path === '/explore' || path.startsWith('/s/')
  if (step === 'item' || step === 'publish') return wishlistId ? path === `/lists/${wishlistId}/edit` : /^\/lists\/[^/]+\/edit$/.test(path)
  return path === tourTarget(step, wishlistId)
}

let inflight: Promise<TourState | null> | null = null
export function useOnboarding() {
  const state = useState<TourState | null>('onboarding', () => null)
  const { user } = useAuth()
  const { api } = useApi()
  // 只有後端明確回 false 才算進行中：舊版 API 沒有這個欄位時不打擾
  const pending = computed(() => user.value?.onboarding_done === false)
  const active = computed(() => pending.value && !!state.value && !state.value.done)
  // 同時進行中的請求共用（導覽條與儀表板同頁掛載時只打一次）
  function refresh(): Promise<TourState | null> {
    if (!pending.value) { state.value = null; return Promise.resolve(null) }
    return inflight ??= api('/me/onboarding', { noRedirect: true }).then((r: TourState) => { if (pending.value) state.value = r }, () => {}) // 失敗保留前值，導覽不擋主要功能
      .then(() => state.value).finally(() => { inflight = null })
  }
  /** 已載入就沿用（換頁不重抓）；步驟推進靠各動作之後的 refresh() */
  const ensure = () => state.value ? Promise.resolve(state.value) : refresh()
  /** done=true：完成或跳過；false：重新開始（設定頁） */
  async function finish(done = true) {
    const prev = state.value, flag = (v: boolean) => { if (user.value) user.value = { ...user.value, onboarding_done: v } }
    if (done) flag(true) // 樂觀：導覽條立刻消失，失敗再還原
    try { state.value = await api('/me/onboarding', { method: 'PATCH', body: { done }, noRedirect: true }) }
    catch (e) { if (done) { flag(false); state.value = prev } throw e }
    flag(done)
    return state.value
  }
  return { state, active, pending, refresh, ensure, finish }
}
