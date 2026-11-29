/** 組織申請審核等待：規格承諾 3 個工作天內審核。 */
export const REVIEW_SLA_DAYS = 3

// 台北固定 UTC+8（無日光節約）：平移 8 小時後的 UTC 日序即台北日期
const DAY = 86400000
const taipeiDay = (ms: number) => Math.floor((ms + 8 * 3600000) / DAY)

/**
 * 送審後已過幾個工作日（週一至週五，台北時區）：算「送審日之後、到現在這天（含）」的平日數。
 * shortcut: 不處理國定假日與補班日，需要時再接行事曆；後端每日摘要用較寬鬆的 5 個日曆天。
 */
export function workdaysWaited(since: string, now: number = Date.now()): number {
  const a = taipeiDay(new Date(since).getTime()), b = taipeiDay(now)
  let n = 0
  for (let d = a + 1; d <= b; d++) {
    const dow = (d + 4) % 7 // 1970-01-01 是週四；0=週日 6=週六
    if (dow !== 0 && dow !== 6) n++
  }
  return n
}

/** 超過第 3 個工作日（第 4 個工作日起）算逾期；剛好第 3 天仍在承諾內 */
export const isReviewOverdue = (since: string, now: number = Date.now()): boolean => workdaysWaited(since, now) > REVIEW_SLA_DAYS
