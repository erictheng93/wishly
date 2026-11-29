import { describe, expect, it } from 'vitest'
import { isReviewOverdue, workdaysWaited } from '../app/utils/reviewWait'

const tp = (s: string) => new Date(`${s}+08:00`).getTime() // 台北時間
describe('reviewWait', () => {
  it('同一天為 0', () => expect(workdaysWaited('2026-11-23T09:00:00+08:00', tp('2026-11-23T20:00:00'))).toBe(0))
  it('週五傍晚送審：週末不算，週一 1、週三 3（未逾期）、週四逾期', () => {
    const s = '2026-11-27T18:00:00+08:00' // 週五
    expect(workdaysWaited(s, tp('2026-11-28T10:00:00'))).toBe(0)
    expect(workdaysWaited(s, tp('2026-11-30T10:00:00'))).toBe(1)
    expect(workdaysWaited(s, tp('2026-12-02T23:59:00'))).toBe(3)
    expect(isReviewOverdue(s, tp('2026-12-02T23:59:00'))).toBe(false)
    expect(isReviewOverdue(s, tp('2026-12-03T00:01:00'))).toBe(true)
  })
  it('週一送審：週四為第 3 個工作日未逾期，週五逾期', () => {
    const s = '2026-11-23T10:00:00+08:00'
    expect(isReviewOverdue(s, tp('2026-11-26T18:00:00'))).toBe(false)
    expect(isReviewOverdue(s, tp('2026-11-27T08:00:00'))).toBe(true)
  })
  it('以台北日期為準：UTC 週五 17:00（台北週六 01:00）視為週六送審', () => {
    expect(workdaysWaited('2026-11-27T17:00:00Z', tp('2026-11-30T10:00:00'))).toBe(1)
  })
})
