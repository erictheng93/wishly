import { expect, test, type Page, type Response, type Route } from '@playwright/test'
import { loginBrowser, registerUser, sql, uid, watchProblems } from './helpers'

const TILES = 'https://wmts.nlsc.gov.tw/**'
// 256×256 全白：真實圖磚的大小（1×1 會被當成空圖磚）
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAQAAAAEAAQAAAAB0CZXLAAAAM0lEQVR42u3KoQEAAAwCIP9/Wk9YXYBMeoggCIIgCIIgCIIgCIIgCIIgCIIgCIIgCMLvMPPS4dI8z/G7AAAAAElFTkSuQmCC', 'base64')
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
    // 滑鼠：點地圖放圖釘、再點別處會移動（起始畫面涵蓋全臺，中央偏右是臺灣本島）
    const canvas = picker.locator('canvas'), pin = picker.locator('.maplibregl-marker')
    await canvas.scrollIntoViewIfNeeded()
    const box = (await canvas.boundingBox())!, at = (dx: number, dy: number) => ({ x: box.width / 2 + dx, y: box.height / 2 + dy })
    await canvas.click({ position: at(40, 0) })
    await expect(status).toContainText('已設定')
    await expect(pin).toBeVisible()
    const first = await status.innerText()
    await canvas.click({ position: at(20, 40) })
    await expect(status).not.toHaveText(first)
    // 點圖釘本身不會移動它
    const second = await status.innerText()
    await pin.click()
    await expect(status).toHaveText(second)
    // 拖曳圖釘：範圍內更新座標；拖到最左側（範圍外）顯示訊息並彈回原位
    const drag = async (dx: number, dy: number) => {
      const b = (await pin.boundingBox())!, x = b.x + b.width / 2, y = b.y + b.height / 2
      await p.mouse.move(x, y); await p.mouse.down(); await p.mouse.move(x + dx, y + dy, { steps: 8 }); await p.mouse.up()
    }
    await drag(25, -45)
    await expect(status).not.toHaveText(second)
    const third = await status.innerText(), home = (await pin.boundingBox())!
    await drag(-(box.width / 2), 0)
    await expect(picker.getByRole('alert')).toContainText('位置必須在臺灣')
    await expect(status).toHaveText(third)
    await expect.poll(async () => Math.abs((await pin.boundingBox())!.x - home.x)).toBeLessThan(1)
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
    const unsaved = p.getByText('有未儲存的變更', { exact: true })
    await expect(unsaved).toHaveCount(0)
    await canvas.click({ position: { x: 60, y: 60 } })
    await expect(status).not.toHaveText(before)
    await expect(unsaved).toBeVisible()
    await picker.getByRole('button', { name: '清除位置' }).click()
    await p.getByRole('button', { name: '儲存位置' }).click()
    await expect(p.getByText('已儲存', { exact: true })).toBeVisible()
    await expect(unsaved).toHaveCount(0)
    expect(sql(`SELECT site_lat IS NULL FROM wishlists WHERE slug = '${slug}'`)).toBe('t')
  } finally { await ctx.close() }
})

// MapLibre 遇到 404 圖磚不發 error 事件；國土測繪中心缺圖時回 200 加 0 位元組，MapLibre 會當成載入成功
for (const [how, fail] of [
  ['連線失敗', (r: Route) => r.abort()],
  ['404', (r: Route) => r.fulfill({ status: 404, headers: { 'Access-Control-Allow-Origin': '*' } })],
  ['200 空內容', (r: Route) => r.fulfill({ status: 200, contentType: 'image/gif', headers: { 'Access-Control-Allow-Origin': '*' }, body: '' })],
] as const) test(`據點地圖：圖磚全部失敗（${how}）時地圖消失，列表照常可點`, async ({ page }) => {
  const s = await seed('mapfail'), title = `E2E 據點 ${uid()}`
  const slug = s.site(title, [23.669, 121.423])
  let asked = 0
  await page.route(TILES, (r) => { asked++; return fail(r) })
  await page.goto(`/e/${s.slug}`)
  await expect.poll(() => asked).toBeGreaterThan(0)
  await expect(page.getByRole('region', { name: '據點地圖' })).toHaveCount(0)
  await page.getByRole('link', { name: title }).click()
  await expect(page).toHaveURL(new RegExp(`/s/${slug}`))
})

test('據點地圖：封存的據點不能改位置', async ({ page }) => {
  const s = await seed('maparch'), slug = s.site(`E2E 據點 ${uid()}`, [23.669, 121.423])
  const id = sql(`UPDATE wishlists SET status = 'archived', closed_at = now() WHERE slug = '${slug}' RETURNING id`).split('\n')[0]
  await loginBrowser(page.context(), s.owner)
  await fakeTiles(page)
  await page.goto(`/lists/${id}/edit`)
  const picker = page.getByRole('group', { name: '地圖位置（選填）' }), status = picker.getByRole('status')
  await expect(status).toContainText('緯度 23.669、經度 121.423')
  for (const name of ['放在地圖中央', '使用目前位置', '清除位置']) await expect(picker.getByRole('button', { name })).toBeDisabled()
  await expect(page.getByRole('button', { name: '儲存位置' })).toBeDisabled()
  await expect(picker.locator('.maplibregl-marker')).toBeVisible()
  await picker.locator('canvas').scrollIntoViewIfNeeded()
  const b = (await picker.locator('canvas').boundingBox())!
  await page.mouse.click(b.x + 60, b.y + 60)
  await page.waitForTimeout(500) // 確認「沒有變化」只能等一下再看
  await expect(status).toContainText('緯度 23.669、經度 121.423')
})

// 等平移與排版停下來，再確認小卡（含關閉鈕）完全落在地圖內
async function expectCardInside(page: Page) {
  const box = async (sel: string) => (await page.locator(sel).boundingBox())!
  await expect(async () => {
    const a = await box('.maplibregl-popup-content')
    await page.waitForTimeout(150)
    const c = await box('.maplibregl-popup-content'), m = await box('.rm-map')
    expect(c).toEqual(a)
    expect(c.x).toBeGreaterThanOrEqual(m.x)
    expect(c.y).toBeGreaterThanOrEqual(m.y)
    expect(c.x + c.width).toBeLessThanOrEqual(m.x + m.width)
    expect(c.y + c.height).toBeLessThanOrEqual(m.y + m.height)
  }).toPass({ timeout: 6000 })
}

test('據點地圖：手機寬度逐一開啟分散的據點，小卡都不超出地圖', async ({ page }) => {
  const s = await seed('mapedge')
  const at: [number, number][] = [[25.05, 121.55], [22.75, 121.15], [23.97, 121.6], [22.62, 120.3], [24.15, 120.65]]
  const titles = at.map((p, i) => { const title = `E2E 邊緣據點名稱比較長一點 ${i} ${uid()}`; s.site(title, p); return title })
  await page.setViewportSize({ width: 390, height: 844 })
  await fakeTiles(page)
  await page.goto(`/e/${s.slug}`)
  for (const title of titles) {
    await page.locator('.rm').getByRole('button', { name: title }).press('Enter')
    await expect(page.locator('.rm-card')).toContainText(title)
    await expectCardInside(page)
    await page.keyboard.press('Escape')
  }
})

test('據點地圖：同座標的據點合併成一個標記，小卡列出全部且不超出地圖', async ({ page }) => {
  const s = await seed('mapsame')
  const sites = ['low', 'medium', 'critical', 'high'].map((urgency, i) => {
    const title = `E2E 同址據點 ${i} ${uid()}`, slug = s.site(title, [23.669, 121.423])
    sql(`INSERT INTO wishlist_items (wishlist_id, title, qty_needed, category, urgency) SELECT id, '礦泉水', 5, 'water', '${urgency}' FROM wishlists WHERE slug = '${slug}'`)
    return { title, slug }
  })
  s.site(`E2E 別處據點 ${uid()}`, [23.97, 121.6])
  s.site(`E2E 沒有座標 ${uid()}`)
  await page.setViewportSize({ width: 360, height: 740 })
  await fakeTiles(page)
  await page.goto(`/e/${s.slug}`)
  await expect(page.locator('.rm-pin')).toHaveCount(2)
  await expect(page.locator('.rm')).toContainText('另有 1 個據點未標示位置')
  const marker = page.locator('.rm').getByRole('button', { name: sites[0]!.title })
  for (const x of sites) await expect(marker).toHaveAccessibleName(new RegExp(x.title))
  await expect(marker).toHaveAccessibleName(/\(急缺\)$/)
  await marker.click()
  const links = page.locator('.rm-card').getByRole('link', { name: '前往據點' })
  await expect(links).toHaveCount(4)
  await expectCardInside(page)
  for (const x of sites) await expect(page.locator('.rm-card li', { hasText: x.title })).toContainText('E2E 地圖組織')
  expect((await links.evaluateAll(a => a.map(e => e.getAttribute('href')))).sort()).toEqual(sites.map(x => `/s/${x.slug}`).sort())
  const href = await links.last().getAttribute('href')
  await links.last().click()
  await expect(page).toHaveURL(new RegExp(href!))
})

test('據點地圖：沒有座標的事件不顯示地圖，也不載入 MapLibre 與圖磚', async ({ page }) => {
  const none = await seed('mapnone'), title = `E2E 據點 ${uid()}`
  none.site(title)
  const some = await seed('mapsome')
  some.site(`E2E 據點 ${uid()}`, [23.669, 121.423])
  await fakeTiles(page)
  // 建置檔名是雜湊，看內容才認得出 MapLibre 主套件
  const load = async (slug: string) => {
    const js: Response[] = [], tiles: string[] = []
    const on = (r: Response) => { if (/\.js(\?|$)/.test(r.url())) js.push(r); else if (r.url().includes('nlsc')) tiles.push(r.url()) }
    page.on('response', on)
    await page.goto(`/e/${slug}`)
    await page.waitForLoadState('networkidle')
    page.off('response', on)
    return { tiles: tiles.length, maplibre: (await Promise.all(js.map(r => r.text()))).filter(x => x.includes('maplibregl-canvas')).length }
  }
  expect(await load(none.slug)).toEqual({ tiles: 0, maplibre: 0 })
  await expect(page.getByRole('link', { name: title })).toBeVisible()
  await expect(page.getByRole('region', { name: '據點地圖' })).toHaveCount(0)
  // 對照組：有座標時抓得到，證明上面的判斷有效
  const seen = await load(some.slug)
  expect(seen.maplibre).toBeGreaterThan(0)
  expect(seen.tiles).toBeGreaterThan(0)
})
