// 據點實收 CSV（純函式）：一列 = 一筆實收紀錄；不含認領編號與任何捐助者資訊（D58）
export interface ReceiptsCsvLabels { header: string[], active: string, voided: string }

const tpe = new Intl.DateTimeFormat('en-GB', { timeZone: 'Asia/Taipei', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' })
// 台北時區 YYYY-MM-DD HH:mm（不隨語系變動，方便試算表排序）
export function tpeTime(iso?: string | null): string {
  if (!iso) return ''
  const p = Object.fromEntries(tpe.formatToParts(new Date(iso)).map(x => [x.type, x.value]))
  return `${p.year}-${p.month}-${p.day} ${p.hour}:${p.minute}`
}

// RFC 4180 跳脫 + 公式注入防護（= + - @ Tab CR 開頭補單引號）；數字不處理
export function csvCell(v: string | number | null | undefined): string {
  let s = v == null ? '' : String(v)
  if (typeof v === 'string' && /^[=+\-@\t\r]/.test(s)) s = `'${s}`
  return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s
}

export function receiptsCsv(data: any, l: ReceiptsCsvLabels): string {
  const site = data?.site?.title ?? ''
  const rows: (string | number)[][] = [l.header]
  for (const i of data?.items ?? []) for (const e of i.entries ?? [])
    rows.push([site, i.title, e.qty, tpeTime(e.created_at), e.recorded_by_name ?? '', e.note ?? '', e.voided_at ? l.voided : l.active])
  return '﻿' + rows.map(r => r.map(csvCell).join(',')).join('\r\n') + '\r\n'
}
