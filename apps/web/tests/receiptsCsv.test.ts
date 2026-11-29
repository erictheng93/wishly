import { describe, expect, it } from 'vitest'
import { csvCell, receiptsCsv, tpeTime } from '../app/utils/receiptsCsv'

const L = { header: ['據點', '品項', '數量', '時間', '登記者', '備註', '狀態'], active: '有效', voided: '已作廢' }
const data = {
  site: { title: '據點A' },
  items: [{ title: '瓶裝水', entries: [
    { id: 'x', qty: 3, note: 'a,"b"\nc', recorded_by_name: '小明', created_at: '2026-11-29T16:30:00Z', voided_at: null },
    { id: 'y', qty: 1, note: '=SUM(A1)', recorded_by_name: '@bob', created_at: '2026-11-29T01:05:00Z', voided_at: '2026-11-29T02:00:00Z' },
  ] }, { title: '空品項', entries: [] }],
}

describe('receiptsCsv', () => {
  it('跳脫逗號 / 引號 / 換行', () => {
    expect(csvCell('a,b')).toBe('"a,b"')
    expect(csvCell('say "hi"')).toBe('"say ""hi"""')
    expect(csvCell('l1\nl2')).toBe('"l1\nl2"')
  })
  it('公式注入前綴；數字不處理', () => {
    for (const s of ['=1+1', '+1', '-1', '@x', '\tx', '\rx']) expect(csvCell(s).replace(/"/g, '').startsWith("'")).toBe(true)
    expect(csvCell(-5)).toBe('-5')
  })
  it('BOM、CRLF、台北時間、作廢狀態', () => {
    const s = receiptsCsv(data, L)
    expect(s.startsWith('﻿據點,')).toBe(true)
    const lines = s.slice(1).split('\r\n')
    expect(lines[0]).toBe('據點,品項,數量,時間,登記者,備註,狀態')
    expect(lines[1]).toBe('據點A,瓶裝水,3,2026-11-30 00:30,小明,"a,""b""\nc",有效')
    expect(lines[2]).toBe("據點A,瓶裝水,1,2026-11-29 09:05,'@bob,'=SUM(A1),已作廢")
    expect(s.endsWith('\r\n')).toBe(true)
  })
  it('空資料只有表頭', () => {
    expect(receiptsCsv({ site: { title: 'x' }, items: [{ title: 'a', entries: [] }] }, L)).toBe('﻿' + L.header.join(',') + '\r\n')
    expect(tpeTime(null)).toBe('')
  })
})
