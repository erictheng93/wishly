import { expect, request as pwRequest, type APIRequestContext, type BrowserContext, type Page } from '@playwright/test'
import { randomBytes } from 'node:crypto'
import { API, E2E_DB, MAILPIT, WEB } from './support/env'
// @ts-expect-error 純 JS 模組（也給 reset-db.mjs 用）
import { psql } from './support/psql.mjs'

export const PASSWORD = 'e2e-Passw0rd!'
/** 每次執行不同的過去日期（10~1100 天前）：「相似事件」只看前後 7 天且最多 10 筆，用固定的今天會讓各 spec / project 的事件互相擠掉 */
export const randomPastDate = () => new Date(Date.now() - (10 + Math.floor(Math.random() * 1090)) * 864e5).toLocaleDateString('sv-SE', { timeZone: 'Asia/Taipei' })
export const uid = () => randomBytes(5).toString('hex')
export const newEmail = (tag = 'u') => `e2e-${tag}-${uid()}@example.com`

// ---------- Mailpit ----------
type Msg = { ID: string; Subject: string; To: { Address: string }[] }
/** 等到寄給 to 的信（可選 subject 過濾），回傳純文字內文。Mailpit 是共用的，所以一律以唯一收件人過濾。 */
export async function waitForMail(to: string, opts: { subject?: RegExp; after?: number } = {}): Promise<{ id: string; subject: string; text: string }> {
  const api = await pwRequest.newContext()
  try {
    let found: Msg | undefined
    await expect.poll(async () => {
      const r = await api.get(`${MAILPIT}/api/v1/search`, { params: { query: `to:${to}` } })
      const list: Msg[] = (await r.json()).messages ?? []
      found = list.find(m => !opts.subject || opts.subject.test(m.Subject))
      return !!found
    }, { message: `等不到寄給 ${to} 的信`, timeout: 20_000, intervals: [200, 300, 500, 1000] }).toBe(true)
    const m = await (await api.get(`${MAILPIT}/api/v1/message/${found!.ID}`)).json()
    return { id: found!.ID, subject: found!.Subject, text: m.Text as string }
  } finally { await api.dispose() }
}
/** 取得 OTP；同一 email 後來又寄一封時，傳 skip 排除舊的驗證碼 */
export async function waitForOtp(email: string, subject?: RegExp): Promise<string> {
  const m = await waitForMail(email, { subject })
  const code = m.text.match(/(\d{6})/)?.[1]
  if (!code) throw new Error(`信件內沒有驗證碼：${m.text}`)
  return code
}

// ---------- DB（psql 子行程，不新增 npm 依賴）----------
const q = (s: string) => s.replace(/'/g, "''")
export const sql = (stmt: string): string => psql(E2E_DB, stmt).trim()
export function makeStaff(email: string) {
  const n = sql(`UPDATE users SET is_staff = true WHERE email = '${q(email)}' RETURNING 1`)
  if (n.split('\n')[0] !== '1') throw new Error(`找不到使用者 ${email}`)
}
/** e2e 全部從同一個 IP 打 API：每 IP 的 OTP / 註冊限流（otp_req、otp_ver…）會累積，建立測試帳號前先清掉 */
export const resetOtpLimits = () => sql(`DELETE FROM rate_limits WHERE key LIKE 'otp\\_%'`)
/** OTP「每 (請求者 IP, email) 60 秒間隔」記在 rate_limits；需要在同一個 email 連續取第二封信時把它清掉 */
export const skipOtpCooldown = (email: string) => sql(`DELETE FROM rate_limits WHERE key LIKE 'otp_gap:%:${q(email)}'`)

// ---------- API（創建者）----------
export const apiCtx = (): Promise<APIRequestContext> => pwRequest.newContext({ baseURL: API + '/api/v1/', extraHTTPHeaders: { Origin: 'http://localhost:3012' } })
const must = async (r: import('@playwright/test').APIResponse, what: string) => {
  if (!r.ok()) throw new Error(`${what} 失敗：${r.status()} ${await r.text()}`)
  return r
}

export type User = { email: string; password: string; name: string; api: APIRequestContext }
/** 以 API 註冊（OTP 從 Mailpit 取）並登入；回傳帶 session cookie 的 request context。
 * 預設跳過新手導覽（D66），免得導覽條與 /welcome 導頁干擾其他流程；測導覽本身時傳 onboarding: true */
export async function registerUser(opts: { name?: string; tag?: string; onboarding?: boolean } = {}): Promise<User> {
  const email = newEmail(opts.tag), name = opts.name ?? `創建者${uid().slice(0, 4)}`
  const api = await apiCtx()
  resetOtpLimits()
  const r = await must(await api.post('auth/register', { data: { email, password: PASSWORD, display_name: name } }), '註冊')
  const { challenge_id } = await r.json()
  const code = await waitForOtp(email)
  await must(await api.post('auth/register/verify', { data: { email, code, challenge_id } }), '驗證註冊')
  if (!opts.onboarding) await must(await api.patch('me/onboarding', { data: { done: true } }), '跳過新手導覽')
  return { email, password: PASSWORD, name, api }
}

export type ListOpts = { title?: string; surprise?: boolean; showNames?: boolean; items?: { title: string; qty?: number }[]; publish?: boolean }
export type List = { id: string; slug: string; title: string; items: { id: string; title: string }[] }
/** 建立清單 + 品項 + （預設）發佈 */
export async function createList(user: User, o: ListOpts = {}): Promise<List> {
  const title = o.title ?? `E2E 清單 ${uid()}`
  const body: any = { type: 'registry', title, visibility: 'public', surprise_mode: !!o.surprise, show_claimer_names: !!o.showNames }
  if (o.surprise) body.event_date = new Date(Date.now() + 30 * 864e5 + 8 * 36e5).toISOString().slice(0, 10)
  const w = await (await must(await user.api.post('wishlists', { data: body }), '建立清單')).json()
  const items = []
  for (const it of o.items ?? [{ title: '奶瓶', qty: 1 }]) {
    const r = await (await must(await user.api.post(`wishlists/${w.id}/items`, { data: { title: it.title, qty_needed: it.qty ?? 1, priority: 'medium', funding_mode: 'quantity' } }), '新增品項')).json()
    items.push({ id: r.id as string, title: it.title })
  }
  let slug = w.slug as string | undefined
  if (o.publish !== false) {
    const cur = await (await must(await user.api.get(`wishlists/${w.id}`), '讀取清單')).json()
    const p = await (await must(await user.api.patch(`wishlists/${w.id}`, { data: { status: 'active', expected_updated_at: cur.wishlist.updated_at } }), '發佈')).json()
    slug = p.slug ?? cur.wishlist.slug
  }
  slug ??= (await (await user.api.get(`wishlists/${w.id}`)).json()).wishlist.slug
  return { id: w.id, slug: slug!, title, items }
}

/** 把 API context 的 session cookie 帶進瀏覽器 context（跳過 UI 登入） */
export async function loginBrowser(ctx: BrowserContext, user: User) {
  // ws_hint：真實瀏覽器登入後由 fetchMe 設在網頁網域；分享頁沒有它就當匿名、不打 /me
  await ctx.addCookies([...(await user.api.storageState()).cookies, { name: 'ws_hint', value: 'true', url: WEB }])
}

/** 用 UI 登入（密碼） */
export async function uiLogin(page: Page, email: string, password: string) {
  await page.goto('/login')
  await page.getByLabel('Email').fill(email)
  await page.getByLabel('密碼').fill(password)
  await page.getByRole('button', { name: '登入', exact: true }).click()
}

// ---------- 認捐（需登入會員）----------
/** 註冊會員（OTP 從 Mailpit 取）並把 session 帶進該頁的 browser context；之後這頁就是已登入狀態 */
export async function signInPage(page: Page, opts: { name?: string; tag?: string } = {}): Promise<User> {
  const u = await registerUser({ tag: 'member', ...opts })
  await loginBrowser(page.context(), u)
  return u
}

/** 以 API 作為會員認捐（沒傳 user 就臨時註冊一位）；回傳 claim 回應 */
export async function memberClaim(itemId: string, qty = 1, user?: User) {
  const u = user ?? await registerUser({ tag: 'claimer' })
  try {
    const r = await must(await u.api.post(`items/${itemId}/claims`, { data: { qty }, headers: { 'Idempotency-Key': crypto.randomUUID() } }), '會員認捐')
    return await r.json()
  } finally { if (!user) await u.api.dispose() }
}

/** 收集頁面的 console error 與失敗請求（4xx/5xx），給煙霧測試用 */
export function watchProblems(page: Page, ignore: RegExp[] = []) {
  const problems: string[] = []
  // 預期內：未登入 / 無訪客身分時，前端會探測 /me、/guest/me，401 是正常答案（瀏覽器仍會印一行 console error）
  const expected = [/^401 .*\/api\/v1\/(guest\/)?me(\?|$)/, /^Failed to load resource: .*status of 401/]
  const skip = (s: string) => [...expected, ...ignore].some(r => r.test(s))
  page.on('console', m => { if (m.type() === 'error' && !skip(m.text())) problems.push(`console: ${m.text()}`) })
  page.on('pageerror', e => problems.push(`pageerror: ${e.message}`))
  page.on('response', r => { if (r.status() >= 400 && !skip(`${r.status()} ${r.url()}`)) problems.push(`${r.status()} ${r.url()}`) })
  return problems
}

/** 透過 UI 認捐品項（page 必須已登入，見 signInPage）。回傳後停在成功畫面 */
export async function claimViaUi(page: Page, itemTitle: string, qty = 1) {
  const sheet = page.getByRole('dialog')
  await page.locator('li.g-card', { hasText: itemTitle }).getByRole('button', { name: '我來送' }).click()
  for (let i = 1; i < qty; i++) await sheet.getByRole('button', { name: '增加' }).click()
  await sheet.getByRole('button', { name: '確定要送' }).click()
  await expect(page.getByRole('heading', { name: '✓ 這份交給你了！' })).toBeVisible()
}
