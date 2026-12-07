import { expect, test, type Page } from '@playwright/test'
import { loginBrowser, makeStaff, memberClaim, registerUser, sql, uid } from './helpers'

// 公益清單（組織清單：沒有事件、沒有許可）。截圖只在設 SHOTS=1 時輸出到 .shots/
// 等進場動畫結束再拍，否則畫面是半透明的
const shot = async (p: Page, name: string) => { if (process.env.SHOTS) { await p.waitForTimeout(1200); await p.screenshot({ path: `.shots/${name}`, fullPage: true }) } }

async function mkOrg(tag: string, opts: { permit: boolean }) {
  const u = await registerUser({ tag })
  const userId = (await (await u.api.get('me')).json()).id as string
  const name = `E2E 公益組織 ${uid()}`
  const org = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, intro, verification_status, verified_at, created_by)
    VALUES (substr(md5(random()::text), 1, 10), '${name}', '${name}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', '陪伴孩子長大的育幼機構。', 'verified', now(), '${userId}') RETURNING id`).split('\n')[0]!
  sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${org}', '${userId}', 'owner')`)
  if (opts.permit) sql(`INSERT INTO org_permits (org_id, permit_no, valid_from, valid_to, status) VALUES ('${org}', 'P-${uid()}', current_date - 1, current_date + 90, 'approved')`)
  return { u, userId, org, name, slug: sql(`SELECT slug FROM organizations WHERE id = '${org}'`) }
}

test('公益清單：無許可組織建立 → 加品項 → 上線 → 訪客從組織頁進入 → 認捐 → 暫停', async ({ browser }) => {
  const o = await mkOrg('gen', { permit: false })
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await loginBrowser(ctx, o.u)
  const p = await ctx.newPage()
  const vctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  try {
    // 沒有有效許可：不給救災入口，只引導公益清單
    await p.goto(`/orgs/${o.org}`)
    await expect(p.getByRole('link', { name: '新增公益清單' })).toBeVisible()
    await expect(p.getByRole('link', { name: '新增據點' })).toHaveCount(0)
    await expect(p.getByRole('link', { name: '新增事件' })).toHaveCount(0)
    await expect(p.getByText('目前沒有有效的勸募許可，無法建立救災事件與據點').first()).toBeVisible()
    await expect(p.getByRole('link', { name: '建立公益清單' })).toBeVisible()
    await expect(p.getByRole('link', { name: '建立救災事件' })).toHaveCount(0)
    await shot(p, 'general-console-no-permit.png')

    await p.getByRole('link', { name: '新增公益清單' }).click()
    await expect(p).toHaveURL(/\/sites\/new\?general=1$/)
    await expect(p.locator('select[name=event_id]')).toHaveCount(0)
    await expect(p.locator('select[name=permit_id]')).toHaveCount(0)
    const title = `E2E 公益清單 ${uid()}`
    await p.locator('input[name=title]').fill(title)
    await p.locator('input[name=site_address]').fill('臺北市中正區重慶南路一段 1 號')
    await p.locator('input[name=recipient_name]').fill('王小明')
    await p.locator('input[name=recipient_phone]').fill('0912345678')
    await shot(p, 'general-new.png')
    await p.getByRole('button', { name: '建立公益清單' }).click()
    await expect(p).toHaveURL(/\/lists\/[0-9a-f-]+\/edit$/)
    const wid = new URL(p.url()).pathname.split('/')[2]!
    expect(sql(`SELECT coalesce(event_id::text,'-') || '/' || coalesce(permit_id::text,'-') FROM wishlists WHERE id = '${wid}'`)).toBe('-/-')

    // 編輯頁：沒有許可選單，用詞是「清單」；狀態與地址仍在
    await p.getByRole('button', { name: /新增品項/ }).click()
    await p.getByLabel('名稱（必填）').fill('白米')
    await p.locator('select[name=category]').selectOption('food')
    await p.locator('select[name=urgency]').selectOption('high')
    await p.getByRole('button', { name: '儲存品項' }).click()
    await expect(p.getByText('白米')).toBeVisible()
    await expect(p.locator('select[name=permit_id]')).toHaveCount(0)
    await expect(p.locator('select[name=site_status]')).toBeVisible()
    await expect(p.getByText('清單狀態')).toBeVisible()
    await expect(p.getByText('據點狀態')).toHaveCount(0)
    // 只有數量品項：不顯示「暫停不退贊助點數」說明；加眾籌品項後才顯示
    await expect(p.getByText('不會自動退回眾籌品項已收到')).toHaveCount(0)
    const dl = new Date(Date.now() + 7 * 864e5).toISOString()
    const cf = await o.u.api.post(`wishlists/${wid}/items`, { data: { title: '眾籌輪椅', funding_mode: 'crowdfund', target_points: 500, funding_deadline: dl, priority: 'medium', category: 'food', urgency: 'high' } })
    expect(cf.status(), await cf.text()).toBe(201)
    await p.reload()
    await expect(p.getByText('不會自動退回眾籌品項已收到')).toBeVisible()
    await shot(p, 'general-edit.png')
    // 收件人電話建立後可改：先看到舊遮罩值，改完重新整理看到新遮罩值（欄位留空 = 不修改姓名）
    await expect(p.getByText('目前：王*明／0912***678')).toBeVisible()
    await p.locator('input[name=recipient_phone]').fill('0922334455')
    await shot(p, 'general-edit-recipient.png')
    await Promise.all([p.waitForResponse(r => r.request().method() === 'PATCH' && r.ok()), p.getByRole('button', { name: '儲存收件人' }).click()])
    await p.reload()
    await expect(p.getByText('目前：王*明／0922***455')).toBeVisible()
    if (process.env.SHOTS) { await p.setViewportSize({ width: 390, height: 844 }); await shot(p, 'general-edit-recipient-390.png'); await p.setViewportSize({ width: 1280, height: 900 }) }
    await p.getByRole('button', { name: '發佈並分享' }).click()
    const slug = (await p.locator('#c-share-input').inputValue()).split('/s/')[1]!
    await p.keyboard.press('Escape')

    // 未登入訪客：組織頁列出公益清單（沒有據點就沒有空的據點區塊），點進分享頁
    const v = await vctx.newPage()
    await v.goto(`/o/${o.slug}`)
    await expect(v.getByRole('heading', { name: '公益清單' })).toBeVisible()
    await expect(v.getByText('目前沒有收件中的據點')).toHaveCount(0)
    await shot(v, 'general-org-page.png')
    await v.getByRole('link', { name: title }).click()
    await expect(v).toHaveURL(new RegExp(`/s/${slug}$`))
    await expect(v.getByRole('heading', { name: title })).toBeVisible()
    await expect(v.getByRole('link', { name: o.name })).toBeVisible()
    await expect(v.getByText('所屬事件')).toHaveCount(0)
    await expect(v.getByText('勸募許可')).toHaveCount(0)
    expect(await v.content()).not.toContain(o.u.name)
    // 沒有空段落（沒有建立者、日期時 sx-meta 不輸出）
    expect(await v.locator('p:empty').count()).toBe(0)
    await shot(v, 'general-share.png')

    // 另一位使用者登入認捐
    const itemId = sql(`SELECT id FROM wishlist_items WHERE wishlist_id = '${wid}' AND title = '白米'`)
    const donor = await registerUser({ tag: 'gendonor' })
    await memberClaim(itemId, 1, donor)
    expect(sql(`SELECT count(*) FROM claims WHERE item_id = '${itemId}'`)).toBe('1')

    // 主控台暫停 → 分享頁顯示暫停提示
    await p.goto(`/orgs/${o.org}`)
    await expect(p.getByText('公益清單', { exact: true }).first()).toBeVisible()
    await p.goto(`/lists/${wid}/edit`)
    await p.locator('select[name=site_status]').selectOption('paused')
    await expect.poll(() => sql(`SELECT site_status FROM wishlists WHERE id = '${wid}'`)).toBe('paused')
    await v.goto(`/s/${slug}`)
    await expect(v.getByText('此清單目前暫停收件')).toBeVisible()
    await shot(v, 'general-share-paused.png')
  } finally { await ctx.close(); await vctx.close() }
})

test('公益清單：開關關閉時 ?general=1 導回主控台，且不給入口', async ({ browser }) => {
  const o = await mkOrg('genoff', { permit: false })
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await loginBrowser(ctx, o.u)
  const p = await ctx.newPage()
  try {
    await p.route('**/api/v1/public/status', async (route) => {
      const res = await route.fetch()
      await route.fulfill({ response: res, json: { ...(await res.json()), charity_lists_enabled: false } })
    })
    await p.goto(`/orgs/${o.org}/sites/new?general=1`)
    await expect(p).toHaveURL(new RegExp(`/orgs/${o.org}$`))
    await expect(p.getByRole('link', { name: '新增公益清單' })).toHaveCount(0)
  } finally { await ctx.close() }
})

test('公益清單：與救災據點並列於主控台；救災據點建立表單不變', async ({ browser }) => {
  const o = await mkOrg('genmix', { permit: true })
  const permit = sql(`SELECT id FROM org_permits WHERE org_id = '${o.org}'`)
  const ev = sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES (substr(md5(random()::text), 1, 10), 'E2E 並列事件', 'typhoon', ARRAY['花蓮縣'], current_date, '${o.org}') RETURNING id`).split('\n')[0]
  const ins = (title: string, withEvent: boolean) => sql(`INSERT INTO wishlists (owner_id, type, status, slug, title, visibility, org_id, event_id, permit_id, site_address, site_status)
    VALUES ('${o.userId}', 'relief', 'active', substr(md5(random()::text), 1, 10), '${title}', 'public', '${o.org}', ${withEvent ? `'${ev}', '${permit}'` : 'NULL, NULL'}, '花蓮縣光復鄉中山路一號', 'active') RETURNING id`).split('\n')[0]
  ins('E2E 並列據點', true); ins('E2E 並列公益清單', false)
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await loginBrowser(ctx, o.u)
  const p = await ctx.newPage()
  try {
    await p.goto(`/orgs/${o.org}`)
    await expect(p.getByText('E2E 並列據點')).toBeVisible()
    await expect(p.getByText('E2E 並列公益清單')).toBeVisible()
    await expect(p.locator('.oh-kind')).toHaveCount(1) // 只有公益清單帶類型標籤
    await expect(p.getByRole('link', { name: '新增據點' })).toBeVisible()
    await expect(p.getByRole('link', { name: '新增公益清單' })).toBeVisible()
    await expect(p.getByRole('button', { name: /換用到/ })).toHaveCount(0) // 公益清單不算綁著失效許可
    await shot(p, 'general-console.png')

    await p.goto(`/orgs/${o.org}/sites/new`)
    await expect(p.locator('select[name=event_id]')).toBeVisible()
    await expect(p.locator('select[name=permit_id]')).toBeVisible()
    await expect(p.getByRole('button', { name: '建立據點' })).toBeVisible()
    await shot(p, 'relief-new.png')
  } finally { await ctx.close() }
})

test('公益清單：探索頁用「公益清單」篩選看得到、卡片顯示組織名、點進分享頁', async ({ browser }) => {
  const o = await mkOrg('genexp', { permit: false })
  const title = `E2E 探索公益清單 ${uid()}`
  const slug = sql(`INSERT INTO wishlists (owner_id, type, status, slug, title, visibility, org_id, site_address, site_status)
    VALUES ('${o.userId}', 'relief', 'active', substr(md5(random()::text), 1, 10), '${title}', 'public', '${o.org}', '花蓮縣光復鄉中山路一號', 'active') RETURNING slug`).split('\n')[0]!.trim()
  sql(`INSERT INTO wishlist_items (wishlist_id, title, qty_needed, category, urgency) SELECT id, '白米', 5, 'food', 'high' FROM wishlists WHERE slug = '${slug}'`)
  const vctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  const v = await vctx.newPage()
  try {
    // 新清單是 created_at 最新，篩選後一定在第一頁最前；API 有 10 秒快取，所以重載到出現為止
    await expect(async () => {
      await v.goto('/explore')
      await v.getByRole('button', { name: '公益清單', exact: true }).click()
      await expect(v.getByRole('link', { name: title })).toBeVisible({ timeout: 2000 })
    }).toPass({ timeout: 30000 })
    const card = v.locator('article', { has: v.getByRole('link', { name: title }) })
    await expect(card).toContainText(o.name)
    await expect(card).not.toContainText(o.u.name) // 不露出建立者
    await expect(card.getByRole('link', { name: o.name })).toHaveAttribute('href', `/o/${o.slug}`)
    // 篩選只剩公益清單：個人清單的類型標籤「心願清單」不會出現
    await expect(v.locator('article', { hasText: '心願清單' })).toHaveCount(0)
    await shot(v, 'explore-general.png')
    await card.getByRole('link', { name: title }).click()
    await expect(v).toHaveURL(new RegExp(`/s/${slug}$`))
  } finally { await vctx.close() }
})

// 窄螢幕版面：沿用 responsive.spec.ts 的溢出判定（documentElement.scrollWidth <= innerWidth）
const WIDTHS = [390, 768, 1024]
const noOverflow = (p: Page) => p.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)

test('公益清單：主控台 / 編輯頁 / 組織頁 / 分享頁 / 探索頁在 390、768、1024 寬無橫向溢出', async ({ browser }) => {
  const o = await mkOrg('genrwd', { permit: true })
  const permit = sql(`SELECT id FROM org_permits WHERE org_id = '${o.org}'`)
  const ev = sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES (substr(md5(random()::text), 1, 10), 'E2E 版面事件', 'typhoon', ARRAY['花蓮縣'], current_date, '${o.org}') RETURNING id`).split('\n')[0]
  const longTitle = (k: string) => `E2E 版面測試用的非常長的${k}標題一二三四五六七八九十 ${uid()}`
  const mk = (title: string, withEvent: boolean) => {
    const r = sql(`INSERT INTO wishlists (owner_id, type, status, slug, title, visibility, org_id, event_id, permit_id, site_address, site_status)
      VALUES ('${o.userId}', 'relief', 'active', substr(md5(random()::text), 1, 10), '${title}', 'public', '${o.org}', ${withEvent ? `'${ev}', '${permit}'` : 'NULL, NULL'}, '花蓮縣光復鄉中山路一號', 'active') RETURNING id, slug`).split('\n')[0]!.split('|')
    sql(`INSERT INTO wishlist_items (wishlist_id, title, qty_needed, category, urgency) VALUES ('${r[0]}', '白米', 5, 'food', 'high')`)
    return { id: r[0]!, slug: r[1]!.trim(), title }
  }
  mk(longTitle('救災據點'), true)
  const list = mk(longTitle('公益清單'), false)
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await loginBrowser(ctx, o.u)
  const p = await ctx.newPage()
  const vctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  const v = await vctx.newPage()
  try {
    for (const width of WIDTHS) {
      await p.setViewportSize({ width, height: 900 }); await v.setViewportSize({ width, height: 900 })
      await test.step(`主控台 @${width}`, async () => {
        await p.goto(`/orgs/${o.org}`)
        const rows = p.locator('.oh-list li', { has: p.locator('.oh-acts a:nth-child(3)') })
        await expect(rows).toHaveCount(2)
        expect(await noOverflow(p)).toBe(true)
        if (width >= 768) for (const row of await rows.all()) { // 動作連結（編輯 / 實收登記 / 公開頁）同一行
          const ys = await Promise.all((await row.locator('.oh-acts a').all()).map(async a => Math.round((await a.boundingBox())!.y)))
          expect(ys).toHaveLength(3)
          expect(Math.max(...ys) - Math.min(...ys), `動作連結 y：${ys}`).toBeLessThanOrEqual(2) // 次像素取整會差 1px
        }
      })
      await test.step(`編輯頁 @${width}`, async () => {
        await p.goto(`/lists/${list.id}/edit`)
        await expect(p.locator('input[name=recipient_phone]')).toBeVisible()
        expect(await noOverflow(p)).toBe(true)
      })
      await test.step(`組織公開頁 @${width}`, async () => {
        await v.goto(`/o/${o.slug}`)
        await expect(v.getByRole('heading', { name: '公益清單' })).toBeVisible()
        await expect(v.getByRole('link', { name: list.title })).toBeVisible()
        expect(await noOverflow(v)).toBe(true)
      })
      await test.step(`分享頁 @${width}`, async () => {
        await v.goto(`/s/${list.slug}`)
        await expect(v.getByRole('heading', { level: 1 })).toBeVisible()
        expect(await noOverflow(v)).toBe(true)
      })
      await test.step(`探索頁（公益清單篩選）@${width}`, async () => {
        // API 有 10 秒快取，重載到新清單出現為止
        await expect(async () => {
          await v.goto('/explore')
          await v.getByRole('button', { name: '公益清單', exact: true }).click()
          await expect(v.getByRole('link', { name: list.title })).toBeVisible({ timeout: 2000 })
        }).toPass({ timeout: 30000 })
        expect(await noOverflow(v)).toBe(true)
      })
    }
  } finally { await ctx.close(); await vctx.close() }
})

// 後台分析：清單類型分佈把公益清單與救災分開；小樣本抑制（< 5 筆回 null），所以至少建 5 份
test('後台分析：清單類型出現「公益清單」標籤，且不露出原始鍵 charity', async ({ browser }) => {
  const o = await mkOrg('genana', { permit: false })
  for (let i = 0; i < 5; i++) sql(`INSERT INTO wishlists (owner_id, type, status, slug, title, visibility, org_id, site_address, site_status)
    VALUES ('${o.userId}', 'relief', 'active', substr(md5(random()::text), 1, 10), 'E2E 分析公益清單 ${i}', 'public', '${o.org}', '花蓮縣光復鄉中山路一號', 'active')`)
  const staff = await registerUser({ tag: 'anastaff' })
  makeStaff(staff.email)
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await loginBrowser(ctx, staff)
  const p = await ctx.newPage()
  try {
    await p.goto('/admin/analytics')
    await expect(p.getByText('清單類型')).toBeVisible()
    await expect(p.getByText('公益清單', { exact: true })).toBeVisible()
    await expect(p.locator('main')).not.toContainText('charity')
  } finally { await ctx.close() }
})
