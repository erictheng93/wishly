// 組織申請表共用：統編檢查、步驟判斷、欄位可編輯性
export const ORG_TYPES = ['association', 'foundation', 'religious', 'other'] as const

// 統編檢查碼（與後端同演算法）：權重 1,2,1,2,1,2,4,1 各積的數字和，可被 5 整除；第 7 碼為 7 時差 1 也算
export function taxIdOk(s: string): boolean {
  if (!/^\d{8}$/.test(s)) return false
  const w = [1, 2, 1, 2, 1, 2, 4, 1]
  const sum = [...s].reduce((a, c, i) => { const p = Number(c) * w[i]!; return a + Math.floor(p / 10) + (p % 10) }, 0)
  return sum % 5 === 0 || (s[6] === '7' && (sum + 1) % 5 === 0)
}

export type OrgForm = Record<string, any> & { verification_status?: string, flagged_fields?: string[], documents?: { kind: string }[] }

// 依缺漏欄位決定從第幾步繼續
// charity＝公益清單開關開啟：勸募許可改選填（登記證照舊必填）
export function stepOf(o: OrgForm, permits: unknown[] = [], charity = false): 1 | 2 | 3 | 4 {
  if (!o.legal_name || !o.display_name || !o.org_type || !taxIdOk(o.tax_id ?? '') || !o.registration_no || !o.authority) return 1
  if (!o.rep_name || !o.contact_name || !o.contact_phone || !o.public_email) return 2
  const kinds = new Set((o.documents ?? []).map(d => d.kind))
  if (!kinds.has('registration') || (!charity && (!kinds.has('permit') || !permits.length))) return 3
  return 4
}

// needs_changes 只開放被點名的欄位；草稿全開；其餘狀態唯讀
export function editable(o: OrgForm, field: string): boolean {
  if (o.verification_status === 'needs_changes') return !!o.flagged_fields?.includes(field)
  return !o.verification_status || o.verification_status === 'draft'
}

// 申請第 3 步（文件與許可）能否往下：至少 1 份登記證與 1 筆許可；已選許可檔卻沒按「新增」要先擋。回傳錯誤 i18n key
// charity 開啟時許可選填，但填到一半（有字號 / 日期卻沒新增）仍擋；關閉時不看 partial，行為與舊版相同
export function permitStepError(o: OrgForm | null, permits: unknown[], pendingFile: boolean, charity = false, partial = false): string | null {
  if (pendingFile) return 'org.apply.permitPending'
  if (charity && partial) return 'org.apply.permitPartial'
  const hasReg = (o?.documents ?? []).some(d => d.kind === 'registration')
  if (hasReg && (charity || permits.length)) return null
  return charity ? 'org.apply.regRequired' : 'org.apply.docsRequired'
}

export type NextStep = { key: 'event' | 'site' | 'live' | 'list' | 'liveList', done: boolean }
// 組織主控台「接下來」，全由該頁已載入的事件與據點推導；據點可掛在別的組織建立的事件下（自己的事件清單可為空），所以有據點也算已選定事件；上線＝據點 status 與 site_status 皆 active
// 沒有有效許可的組織不能開救災據點：略過事件與據點，開關開啟時改引導建立公益清單（hasPermit 預設 true，維持原三步）
export function nextSteps(events: unknown[], sites: { status?: string, site_status?: string }[], opts: { hasPermit?: boolean, charity?: boolean } = {}): NextStep[] {
  const live = sites.some(s => s.status === 'active' && s.site_status === 'active')
  if (opts.hasPermit === false) {
    return opts.charity ? [{ key: 'list', done: sites.length > 0 }, { key: 'liveList', done: live }] : []
  }
  return [
    { key: 'event', done: events.length > 0 || sites.length > 0 },
    { key: 'site', done: sites.length > 0 },
    { key: 'live', done: live },
  ]
}

// 綁著失效許可的據點：未關閉、有 permit_id 且該許可已不可用；公益清單（permit_id 為 null）永遠不算
export function staleSites<S extends { status?: string, permit_id?: string | null }, P extends { id: string }>(sites: S[], permits: P[], usable: (p: P) => boolean): S[] {
  return sites.filter(s => s.status !== 'closed' && !!s.permit_id && !usable(permits.find(p => p.id === s.permit_id) ?? ({} as P)))
}

export const UUID_RE = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i

// 捐助者的認領 QR：站內絕對網址，志工用相機掃會進 /receive，再導到該據點的實收頁
export function receiptQrUrl(origin: string, listSlug: string, claimId: string, itemId: string, qty: number): string {
  const q = new URLSearchParams({ list: listSlug, claim: claimId, item: itemId, qty: String(qty) })
  return `${origin}/receive?${q}`
}

export type ReceiptPrefill = { claim: string, item: string, qty: number }
// 從實收頁 query 解析預填資料：沒帶 claim/item 回 null（一般進入）；格式不對回 'invalid'
export function receiptPrefill(q: Record<string, unknown>): ReceiptPrefill | 'invalid' | null {
  const one = (v: unknown) => (typeof v === 'string' ? v : '')
  const claim = one(q.claim), item = one(q.item), qty = one(q.qty)
  if (!claim && !item) return null
  if (!UUID_RE.test(claim) || !UUID_RE.test(item) || !/^[1-9]\d{0,5}$/.test(qty)) return 'invalid'
  return { claim, item, qty: Number(qty) }
}

// 許可到期倒數：valid_to / today 皆為台北日期 YYYY-MM-DD；已過期或超過 30 天回 null，當天回 0
export function permitDaysLeft(validTo: string, today: string): number | null {
  const d = Math.round((Date.parse(validTo) - Date.parse(today)) / 86400000)
  return d >= 0 && d <= 30 ? d : null
}
