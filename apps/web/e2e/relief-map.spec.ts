import { expect, test, type Page } from '@playwright/test'
import { loginBrowser, registerUser, sql, uid, watchProblems } from './helpers'

const TILES = 'https://wmts.nlsc.gov.tw/**'
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==', 'base64')
const fakeTiles = (p: Page) => p.route(TILES, r => r.fulfill({ contentType: 'image/png', headers: { 'Access-Control-Allow-Origin': '*' }, body: PNG }))

async function seed(tag: string) {
  const owner = await registerUser({ tag })
  const ownerId = (await (await owner.api.get('me')).json()).id as string
  const slug = `v${uid().slice(0, 9)}`
  const orgId = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, verification_status, verified_at, created_by)
    VALUES (substr(md5(random()::text), 1, 10), 'E2E 地圖組織 ${slug}', 'E2E 地圖組織 ${slug}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', 'verified', now(), '${ownerId}') RETURNING id`).split('\n')[0]!
  sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${orgId}', '${ownerId}', 'owner')`)
  const permitId = sql(`INSERT INTO org_permits (org_id, permit_no, valid_from, valid_to, status) VALUES ('${orgId}', 'P-${uid()}', current_date - 1, current_date + 90, 'approved') RETURNING id`).split('\n')[0]!
  const eventId = sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES ('${slug}', 'E2E 地圖事件 ${slug}', 'earthquake', ARRAY['花蓮縣'], current_date, '${orgId}') RETURNING id`).split('\n')[0]!
  const site = (title: string, at?: [number, number]) => {
    const s = `w${uid().slice(0, 9)}`
    sql(`INSERT INTO wishlists (owner_id, type, status, visibility, slug, title, org_id, event_id, permit_id, site_address, site_status, site_lat, site_lng)
      VALUES ('${ownerId}', 'relief', 'active', 'public', '${s}', '${title}', '${orgId}', '${eventId}', '${permitId}', '花蓮縣光復鄉中山路 1 號', 'active', ${at?.[0] ?? 'NULL'}, ${at?.[1] ?? 'NULL'})`)
    return s
  }
  return { owner, orgId, eventId, slug, site }
}

test('據點地圖：建立時放圖釘 → 上線 → 事件頁標記與小卡；編輯頁可清除', async ({ browser }) => {
  const s = await seed('mapown')
  const ctx = await browser.newContext({ permissions: ['geolocation'], geolocation: { latitude: 23.669, longitude: 121.423 } })
  await loginBrowser(ctx, s.owner)
  const p = await ctx.newPage()
  try {
    await fakeTiles(p)
    await p.goto(`/orgs/${s.orgId}/sites/new?event=${s.eventId}`)
    const title = `E2E <b>據點</b> ${uid()}`
    await expect(p.locator('select[name=event_id]')).toHaveValue(s.eventId)
    await p.locator('input[name=title]').fill(title)
    await p.locator('input[name=site_address]').fill('花蓮縣光復鄉中正路 1 號')
    await p.locator('input[name=recipient_name]').fill('王小明')
    await p.locator('input[name=recipient_phone]').fill('0912345678')
    const picker = p.getByRole('group', { name: '地圖位置（選填）' }), status = picker.getByRole('status')
    await expect(status).toContainText('設定後才會出現在事件地圖')
    // 地圖畫布可用鍵盤操作（方向鍵平移）→ 放在中央
    await picker.locator('canvas').press('ArrowLeft')
    await picker.getByRole('button', { name: '放在地圖中央' }).click()
    await expect(status).toContainText('已設定')
    await expect(picker.locator('.maplibregl-marker')).toBeVisible()
    // 目前位置：圖釘與地圖都移過去（再按中央，座標不變）
    await picker.getByRole('button', { name: '使用目前位置' }).click()
    await expect(status).toContainText('緯度 23.669、經度 121.423')
    await picker.getByRole('button', { name: '放在地圖中央' }).click()
    await expect(status).toContainText('緯度 23.669、經度 121.423')
    // 人在國外、拒絕定位：顯示訊息，原圖釘不變
    const before = await status.innerText()
    await ctx.setGeolocation({ latitude: 35.68, longitude: 139.76 })
    await picker.getByRole('button', { name: '使用目前位置' }).click()
    await expect(picker.getByRole('alert')).toContainText('位置必須在臺灣')
    await ctx.clearPermissions()
    await picker.getByRole('button', { name: '使用目前位置' }).click()
    await expect(picker.getByRole('alert')).toContainText('無法取得目前位置')
    await expect(status).toHaveText(before)

    await p.getByRole('button', { name: '建立據點' }).click()
    await expect(p).toHaveURL(/\/lists\/[0-9a-f-]+\/edit$/)
    await p.getByRole('button', { name: /新增品項/ }).click()
    await p.getByLabel('名稱（必填）').fill('瓶裝水')
    await p.locator('select[name=category]').selectOption('water')
    await p.locator('select[name=urgency]').selectOption('critical')
    await p.getByRole('button', { name: '儲存品項' }).click()
    await p.getByRole('button', { name: '發佈並分享' }).click()
    const slug = (await p.locator('#c-share-input').inputValue()).split('/s/')[1]!.slice(0, 10)

    const pub = await ctx.newPage()
    const problems = watchProblems(pub)
    pub.on('console', (m) => { if (/hydration/i.test(m.text())) problems.push(m.text()) })
    await fakeTiles(pub)
    await pub.goto(`/e/${s.slug}`)
    const map = pub.getByRole('region', { name: '據點地圖' }).first()
    const marker = map.getByRole('button', { name: `${title} (急缺)` })
    await marker.press('Enter')
    const link = map.getByRole('link', { name: '前往據點' })
    await expect(link).toBeFocused()
    await expect(link).toHaveAttribute('href', `/s/${slug}`)
    await expect(map.locator('strong')).toHaveText(title) // 名稱當文字顯示，不解析 HTML
    await pub.keyboard.press('Escape')
    await expect(link).toHaveCount(0)
    await expect(marker).toBeFocused()
    await marker.click()
    await link.click()
    await expect(pub).toHaveURL(new RegExp(`/s/${slug}`))
    expect(problems).toEqual([])

    await p.keyboard.press('Escape')
    await p.reload()
    await expect(status).toHaveText(before)
    await picker.getByRole('button', { name: '清除位置' }).click()
    await p.getByRole('button', { name: '儲存位置' }).click()
    await expect(p.getByText('已儲存', { exact: true })).toBeVisible()
    expect(sql(`SELECT site_lat IS NULL FROM wishlists WHERE slug = '${slug}'`)).toBe('t')
  } finally { await ctx.close() }
})

test('據點地圖：圖磚全部失敗時地圖消失，列表照常可點', async ({ page }) => {
  const s = await seed('mapfail'), title = `E2E 據點 ${uid()}`
  const slug = s.site(title, [23.669, 121.423])
  let asked = 0
  await page.route(TILES, (r) => { asked++; return r.abort() })
  await page.goto(`/e/${s.slug}`)
  await expect.poll(() => asked).toBeGreaterThan(0)
  await expect(page.getByRole('region', { name: '據點地圖' })).toHaveCount(0)
  await page.getByRole('link', { name: title }).click()
  await expect(page).toHaveURL(new RegExp(`/s/${slug}`))
})

test('據點地圖：沒有座標的事件不顯示地圖，也不請求圖磚', async ({ page }) => {
  const s = await seed('mapnone'), title = `E2E 據點 ${uid()}`
  s.site(title)
  const asked: string[] = []
  page.on('request', (r) => { if (/nlsc|maplibre/.test(r.url())) asked.push(r.url()) })
  await page.goto(`/e/${s.slug}`)
  await expect(page.getByRole('link', { name: title })).toBeVisible()
  await page.waitForLoadState('networkidle')
  await expect(page.getByRole('region', { name: '據點地圖' })).toHaveCount(0)
  expect(asked).toEqual([])
})
