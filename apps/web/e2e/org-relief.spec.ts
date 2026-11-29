import { expect, test } from '@playwright/test'
import { loginBrowser, memberClaim, registerUser, sql, uid } from './helpers'

// 已審核組織 + 有效許可 + 既有事件 → 查重命中選既有事件 → 建據點 → 加 critical 品項 → 發布 → 公開頁可見
// （後端救災 API 合併後才跑得過）
test('救災：建立據點、加急缺品項、發布後公開頁可見', async ({ browser }) => {
  const owner = await registerUser({ tag: 'reliefowner' })
  const ownerId = (await (await owner.api.get('me')).json()).id as string
  const orgName = `E2E 救災組織 ${uid()}`
  const orgId = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, verification_status, verified_at, created_by)
    VALUES (substr(md5(random()::text), 1, 10), '${orgName}', '${orgName}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', 'verified', now(), '${ownerId}') RETURNING id`).split('\n')[0]
  sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${orgId}', '${ownerId}', 'owner')`)
  sql(`INSERT INTO org_permits (org_id, permit_no, valid_from, valid_to, status) VALUES ('${orgId}', 'P-${uid()}', current_date - 1, current_date + 90, 'approved')`)
  const evName = `E2E 地震 ${uid()}`
  sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES (substr(md5(random()::text), 1, 10), '${evName}', 'earthquake', ARRAY['花蓮縣'], current_date, '${orgId}')`)

  const ctx = await browser.newContext()
  await loginBrowser(ctx, owner)
  const p = await ctx.newPage()
  await p.goto(`/orgs/${orgId}/events/new`)
  await p.locator('select[name=county]').selectOption('花蓮縣')
  await p.locator('input[name=occurred_on]').fill(new Date().toLocaleDateString('sv-SE', { timeZone: 'Asia/Taipei' }))
  await expect(p.getByText(evName)).toBeVisible()
  await p.getByRole('link', { name: '用這個事件建立據點' }).first().click()

  const title = `E2E 據點 ${uid()}`
  await p.locator('select[name=permit_id]').selectOption({ index: 1 })
  await p.locator('input[name=title]').fill(title)
  await p.locator('input[name=site_address]').fill('花蓮縣花蓮市中山路 1 號')
  await p.locator('input[name=recipient_name]').fill('王小明')
  await p.locator('input[name=recipient_phone]').fill('0912345678')
  await p.getByRole('button', { name: '建立據點' }).click()
  await expect(p).toHaveURL(/\/lists\/[0-9a-f-]+\/edit$/)

  await p.getByRole('button', { name: /新增品項/ }).click()
  await p.getByLabel('名稱（必填）').fill('瓶裝水')
  await p.locator('select[name=category]').selectOption('water')
  await p.locator('select[name=urgency]').selectOption('critical')
  await p.getByRole('button', { name: '儲存品項' }).click()
  await expect(p.getByText('瓶裝水')).toBeVisible()
  await p.getByRole('button', { name: '發佈並分享' }).click()

  const slug = (await p.locator('#c-share-input').inputValue()).split('/s/')[1]
  const pub = await ctx.newPage()
  await pub.goto(`/s/${slug}`)
  await expect(pub.getByText(title)).toBeVisible()
  await expect(pub.getByText('瓶裝水')).toBeVisible()
  const wid = new URL(p.url()).pathname.split('/')[2]!
  const itemId = sql(`SELECT id FROM wishlist_items WHERE wishlist_id = '${wid}' AND title = '瓶裝水'`)
  const donor = await registerUser({ tag: 'reliefdonor' })
  const { claim } = await memberClaim(itemId, 1, donor)
  const donorPage = await browser.newPage()
  try {
    await loginBrowser(donorPage.context(), donor)
    await donorPage.goto('/me/claims')
    const reference = donorPage.getByText(claim.id, { exact: true })
    await expect(reference).toBeVisible()
    await p.goto(`/orgs/${orgId}/sites/${wid}/receipts`)
    await p.getByRole('button', { name: '登記實收' }).click()
    await p.getByLabel('認領編號（選填）', { exact: false }).fill(await reference.innerText())
    await p.getByRole('dialog').getByRole('button', { name: '登記', exact: true }).click()
    await expect(p.getByRole('dialog')).toHaveCount(0)
    await donorPage.reload()
    await expect(donorPage.getByText('據點已確認收到物資')).toBeVisible()
    await expect(p.getByText(donor.name, { exact: true })).toHaveCount(0)
  } finally {
    await donorPage.close()
    await ctx.close()
  }
})

// 據點編輯頁的品項列也能登記實收（與實收頁共用同一個對話框元件）
test('救災：從據點編輯頁登記一筆實收', async ({ browser }) => {
  const owner = await registerUser({ tag: 'reliefedit' })
  const ownerId = (await (await owner.api.get('me')).json()).id as string
  const orgName = `E2E 救災組織 ${uid()}`
  const orgId = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, verification_status, verified_at, created_by)
    VALUES (substr(md5(random()::text), 1, 10), '${orgName}', '${orgName}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', 'verified', now(), '${ownerId}') RETURNING id`).split('\n')[0]
  sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${orgId}', '${ownerId}', 'owner')`)
  sql(`INSERT INTO org_permits (org_id, permit_no, valid_from, valid_to, status) VALUES ('${orgId}', 'P-${uid()}', current_date - 1, current_date + 90, 'approved')`)
  sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES (substr(md5(random()::text), 1, 10), 'E2E 地震 ${uid()}', 'earthquake', ARRAY['花蓮縣'], current_date, '${orgId}')`)
  const ctx = await browser.newContext()
  await loginBrowser(ctx, owner)
  const p = await ctx.newPage()
  try {
    await p.goto(`/orgs/${orgId}/events/new`)
    await p.locator('select[name=county]').selectOption('花蓮縣')
    await p.locator('input[name=occurred_on]').fill(new Date().toLocaleDateString('sv-SE', { timeZone: 'Asia/Taipei' }))
    await p.getByRole('link', { name: '用這個事件建立據點' }).first().click()
    await p.locator('select[name=permit_id]').selectOption({ index: 1 })
    await p.locator('input[name=title]').fill(`E2E 據點 ${uid()}`)
    await p.locator('input[name=site_address]').fill('花蓮縣花蓮市中山路 1 號')
    await p.locator('input[name=recipient_name]').fill('王小明')
    await p.locator('input[name=recipient_phone]').fill('0912345678')
    await p.getByRole('button', { name: '建立據點' }).click()
    await expect(p).toHaveURL(/\/lists\/[0-9a-f-]+\/edit$/)
    await p.getByRole('button', { name: /新增品項/ }).click()
    await p.getByLabel('名稱（必填）').fill('瓶裝水')
    await p.locator('select[name=category]').selectOption('water')
    await p.locator('select[name=urgency]').selectOption('critical')
    await p.getByRole('button', { name: '儲存品項' }).click()
    await expect(p.getByText('瓶裝水')).toBeVisible()
    await p.getByRole('button', { name: '發佈並分享' }).click()
    await expect(p.locator('#c-share-input')).toBeVisible()
    await p.keyboard.press('Escape')

    await p.getByRole('button', { name: '登記實收' }).click()
    const dlg = p.getByRole('dialog')
    await dlg.getByLabel('實收數量', { exact: false }).fill('1')
    await dlg.getByLabel('備註', { exact: false }).fill('編輯頁登記')
    await dlg.getByRole('button', { name: '登記', exact: true }).click()
    await expect(p.getByRole('dialog')).toHaveCount(0)
    const wid = new URL(p.url()).pathname.split('/')[2]!
    expect(sql(`SELECT coalesce(sum(qty),0) FROM receipts WHERE wishlist_id = '${wid}' AND voided_at IS NULL`)).toBe('1')
  } finally { await ctx.close() }
})

// 查重會列出別的組織建立的事件；A 組織點「用這個事件建立據點」要能預選並建成（多組織共用同一災害事件）
test('救災：用別的組織建立的事件建立據點', async ({ browser }) => {
  const mkOrg = async (tag: string) => {
    const u = await registerUser({ tag })
    const userId = (await (await u.api.get('me')).json()).id as string
    const name = `E2E 救災組織 ${uid()}`
    const org = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, verification_status, verified_at, created_by)
      VALUES (substr(md5(random()::text), 1, 10), '${name}', '${name}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', 'verified', now(), '${userId}') RETURNING id`).split('\n')[0]
    sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${org}', '${userId}', 'owner')`)
    sql(`INSERT INTO org_permits (org_id, permit_no, valid_from, valid_to, status) VALUES ('${org}', 'P-${uid()}', current_date - 1, current_date + 90, 'approved')`)
    return { u, org }
  }
  const a = await mkOrg('xeva')
  const b = await mkOrg('xevb')
  const evName = `E2E 他組織颱風 ${uid()}`
  const evId = sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES (substr(md5(random()::text), 1, 10), '${evName}', 'typhoon', ARRAY['澎湖縣'], current_date, '${b.org}') RETURNING id`).split('\n')[0]

  const ctx = await browser.newContext()
  await loginBrowser(ctx, a.u)
  const p = await ctx.newPage()
  try {
    await p.goto(`/orgs/${a.org}/events/new`)
    await p.locator('select[name=county]').selectOption('澎湖縣')
    await p.locator('input[name=occurred_on]').fill(new Date().toLocaleDateString('sv-SE', { timeZone: 'Asia/Taipei' }))
    const card = p.locator('article', { hasText: evName })
    await expect(card).toBeVisible()
    await card.getByRole('link', { name: '用這個事件建立據點' }).click()
    await expect(p.locator('select[name=event_id]')).toHaveValue(evId)
    await p.locator('select[name=permit_id]').selectOption({ index: 1 })
    await p.locator('input[name=title]').fill(`E2E 據點 ${uid()}`)
    await p.locator('input[name=site_address]').fill('澎湖縣馬公市中正路 1 號')
    await p.locator('input[name=recipient_name]').fill('王小明')
    await p.locator('input[name=recipient_phone]').fill('0912345678')
    await p.getByRole('button', { name: '建立據點' }).click()
    await expect(p).toHaveURL(/\/lists\/[0-9a-f-]+\/edit$/)
  } finally { await ctx.close() }
})

// 主控台：據點列顯示「尚缺 N 項・已實收 M」、無品項據點導向編輯頁；10 天後到期的許可顯示倒數
test('救災：主控台據點彙總與許可到期倒數', async ({ browser }) => {
  const u = await registerUser({ tag: 'xovw' })
  const userId = (await (await u.api.get('me')).json()).id as string
  const name = `E2E 總覽組織 ${uid()}`
  const org = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, verification_status, verified_at, created_by)
    VALUES (substr(md5(random()::text), 1, 10), '${name}', '${name}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', 'verified', now(), '${userId}') RETURNING id`).split('\n')[0]
  sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${org}', '${userId}', 'owner')`)
  const permit = sql(`INSERT INTO org_permits (org_id, permit_no, valid_from, valid_to, status) VALUES ('${org}', 'P-${uid()}', current_date - 1, current_date + 10, 'approved') RETURNING id`).split('\n')[0]
  const ev = sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES (substr(md5(random()::text), 1, 10), 'E2E 總覽事件', 'typhoon', ARRAY['花蓮縣'], current_date, '${org}') RETURNING id`).split('\n')[0]
  const site = (title: string) => sql(`INSERT INTO wishlists (owner_id, type, status, slug, title, visibility, org_id, event_id, permit_id, site_address, site_status)
    VALUES ('${userId}', 'relief', 'active', substr(md5(random()::text), 1, 10), '${title}', 'public', '${org}', '${ev}', '${permit}', '花蓮縣光復鄉中山路一號', 'active') RETURNING id`).split('\n')[0]
  const full = site('E2E 有缺口據點'); site('E2E 空據點')
  const item = (q: number) => sql(`INSERT INTO wishlist_items (wishlist_id, title, qty_needed, qty_claimed, category, urgency) VALUES ('${full}', '礦泉水', 10, ${q}, 'water', 'high') RETURNING id`).split('\n')[0]
  const a = item(10); item(3)
  sql(`INSERT INTO receipts (item_id, wishlist_id, qty, recorded_by) VALUES ('${a}', '${full}', 4, '${userId}')`)

  const ctx = await browser.newContext()
  await loginBrowser(ctx, u)
  const p = await ctx.newPage()
  try {
    await p.goto(`/orgs/${org}`)
    await expect(p.getByText('尚缺 1 項・已實收 4')).toBeVisible()
    await expect(p.getByRole('link', { name: '尚未加入品項' })).toBeVisible()
    await expect(p.getByText('10 天後到期')).toBeVisible()
    await p.waitForTimeout(800) // 等進場動畫結束再截圖
    await p.screenshot({ path: '.shots/org-console-1280.png', fullPage: true })
    await p.setViewportSize({ width: 390, height: 844 })
    await p.waitForTimeout(800)
    await p.screenshot({ path: '.shots/org-console-390.png', fullPage: true })
  } finally { await ctx.close() }
})
