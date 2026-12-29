import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { expect, test, type Page, type Response, type Route } from '@playwright/test'
import { loginBrowser, registerUser, sql, uid, watchProblems } from './helpers'

const TILES = 'https://wmts.nlsc.gov.tw/**'
// 256×256 全白：真實圖磚的大小（1×1 會被當成空圖磚）
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAQAAAAEAAQAAAAB0CZXLAAAAM0lEQVR42u3KoQEAAAwCIP9/Wk9YXYBMeoggCIIgCIIgCIIgCIIgCIIgCIIgCIIgCMLvMPPS4dI8z/G7AAAAAElFTkSuQmCC', 'base64')
const CORS = { 'Access-Control-Allow-Origin': '*' }
const fakeTiles = (p: Page) => p.route(TILES, r => r.fulfill({ contentType: 'image/png', headers: CORS, body: PNG }))

// 備援圖磚：從正式 R2 的 taiwan-20261228.pmtiles（Protomaps 2026-12-28 建置）裁出光復鄉附近 z11–12。
// 資料 © OpenStreetMap 貢獻者，ODbL 1.0（https://www.openstreetmap.org/copyright）
const PM = readFileSync(fileURLToPath(new URL('./fixtures/hualien-z11-12.pmtiles', import.meta.url)))
const R2 = 'https://media.wishly.tw/**'
/** 模擬 R2：圖磚檔支援 Range，字型與 sprite 給空內容；回傳收到的網址 */
async function fakeR2(p: Page) {
  const urls: string[] = []
  await p.route(R2, (r) => {
    const url = r.request().url()
    urls.push(url)
    if (url.endsWith('.json')) return r.fulfill({ contentType: 'application/json', headers: CORS, body: '{}' })
    if (url.endsWith('.png')) return r.fulfill({ contentType: 'image/png', headers: CORS, body: PNG })
    if (!url.endsWith('.pmtiles')) return r.fulfill({ contentType: 'application/x-protobuf', headers: CORS, body: '' })
    const [, from, to] = r.request().headers().range!.match(/^bytes=(\d+)-(\d+)$/)!
    const body = PM.subarray(+from!, +to! + 1)
    return r.fulfill({ status: 206, contentType: 'application/octet-stream', headers: { ...CORS, 'Content-Range': `bytes ${from}-${+from! + body.length - 1}/${PM.length}` }, body })
  })
  return urls
}

// 國土測繪中心的失效方式。MapLibre 遇到 404 圖磚不發 error 事件；缺圖時回 200 加 0 位元組，MapLibre 會當成載入成功
const FAILS = {
  連線失敗: (r: Route) => r.abort(),
  404: (r: Route) => r.fulfill({ status: 404, headers: CORS }),
  '200 空內容': (r: Route) => r.fulfill({ contentType: 'image/gif', headers: CORS, body: '' }),
  一直不回應: () => {},
}
const region = (p: Page) => p.getByRole('region', { name: '據點地圖' }).first()
const credit = (p: Page) => p.locator('.maplibregl-ctrl-attrib-inner')
// 切換要等 8 秒逾時，比預設的 10 秒寬一點
const SWITCH = { timeout: 15_000 }

async function seed(tag: string) {
  const owner = await registerUser({ tag })
  const ownerId = (await (await owner.api.get('me')).json()).id as string
  const slug = `v${uid().slice(0, 9)}`
  const orgId = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, verification_status, verified_at, created_by)
    VALUES (substr(md5(random()::text), 1, 10), 'E2E 地圖組織 ${slug}', 'E2E 地圖組織 ${slug}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', 'verified', now(), '${ownerId}') RETURNING id`).split('\n')[0]!
  sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${orgId}', '${ownerId}', 'owner')`)
  const permitId = sql(`INSERT INTO org_permits (org_id, permit_no, valid_from, valid_to, status) VALUES ('${orgId}', 'P-${uid()}', current_date - 1, current_date + 90, 'approved') RETURNING id`).split('\n')[0]!
  // 日期放一年前：/e 列表依日期排序、每頁 20 筆，這裡建的事件多，不可把其他測試的事件擠出第一頁
  const eventId = sql(`INSERT INTO relief_events (slug, name, hazard_type, counties, occurred_on, created_by_org) VALUES ('${slug}', 'E2E 地圖事件 ${slug}', 'earthquake', ARRAY['花蓮縣'], current_date - 365, '${orgId}') RETURNING id`).split('\n')[0]!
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

for (const [how, fail] of Object.entries(FAILS)) test(`據點地圖：國土測繪中心失效（${how}）時自動改用 R2，標記照常可用`, async ({ page }) => {
  const s = await seed('mapswitch'), title = `E2E 據點 ${uid()}`
  s.site(title, [23.669, 121.423])
  let asked = 0
  await page.route(TILES, (r) => { asked++; return fail(r) })
  const r2 = await fakeR2(page)
  await page.goto(`/e/${s.slug}`)
  await expect(credit(page)).toContainText('OpenStreetMap', SWITCH)
  await expect(credit(page)).not.toContainText('內政部')
  await expect.poll(() => r2.filter(u => u.endsWith('.pmtiles')).length).toBeGreaterThan(1) // 檔頭之外還讀了圖磚
  expect(asked).toBeGreaterThan(0)
  await page.waitForTimeout(9000) // 超過 R2 階段的逾時：載入成功就不會再被隱藏
  await region(page).getByRole('button', { name: title }).click()
  // 同一分頁之後開的地圖直接用 R2，不再先等一次失敗
  asked = 0
  await region(page).getByRole('link', { name: '前往據點' }).click()
  await expect(page).toHaveURL(/\/s\//)
  await page.goBack()
  await expect(credit(page)).toContainText('OpenStreetMap')
  expect(asked).toBe(0)
})

for (const [how, fail] of Object.entries(FAILS)) test(`據點地圖：兩個來源都失敗（${how}）時地圖消失，列表照常可點`, async ({ page }) => {
  const s = await seed('mapfail'), title = `E2E 據點 ${uid()}`
  const slug = s.site(title, [23.669, 121.423])
  const asked = { nlsc: 0, r2: 0 }
  await page.route(TILES, (r) => { asked.nlsc++; return fail(r) })
  await page.route(R2, (r) => { asked.r2++; return fail(r) })
  await page.goto(`/e/${s.slug}`)
  await expect.poll(() => asked.r2, SWITCH).toBeGreaterThan(0)
  expect(asked.nlsc).toBeGreaterThan(0)
  await expect(page.getByRole('region', { name: '據點地圖' })).toHaveCount(0, SWITCH)
  await page.getByRole('link', { name: title }).click()
  await expect(page).toHaveURL(new RegExp(`/s/${slug}`))
})

test('據點地圖：備援套件載入失敗時地圖消失', async ({ page }) => {
  const s = await seed('mapchunk')
  s.site(`E2E 據點 ${uid()}`, [23.669, 121.423])
  await page.route(TILES, FAILS[404])
  const r2 = await fakeR2(page)
  let blocked = 0
  await page.route('**/_nuxt/*.js', async (r) => {
    const res = await r.fetch()
    if (!(await res.text()).includes('magic number for PMTiles')) return r.fulfill({ response: res })
    blocked++
    return r.abort()
  })
  await page.goto(`/e/${s.slug}`)
  await expect.poll(() => blocked).toBeGreaterThan(0)
  await expect(page.getByRole('region', { name: '據點地圖' })).toHaveCount(0)
  expect(r2).toEqual([])
})

test('據點地圖：切換途中離開頁面不出錯', async ({ page }) => {
  const s = await seed('mapleave'), title = `E2E 據點 ${uid()}`
  s.site(title, [23.669, 121.423])
  const errors: string[] = []
  page.on('pageerror', e => errors.push(String(e)))
  await page.route(TILES, FAILS[404])
  let asked = 0
  await page.route(R2, () => { asked++ })
  await page.goto(`/e/${s.slug}`)
  await expect.poll(() => asked).toBeGreaterThan(0)
  await page.getByRole('link', { name: title }).click()
  await expect(page).toHaveURL(/\/s\//)
  await page.waitForTimeout(9000) // 超過逾時：計時器若沒清掉會在這裡出錯
  expect(errors).toEqual([])
})

for (const how of ['404', '一直不回應'] as const) test(`據點地圖：用到一半才失效（${how}）也會切換，視野與小卡保留`, async ({ page }) => {
  const s = await seed('mapmid'), title = `E2E 據點 ${uid()}`
  s.site(title, [23.669, 121.423]); s.site(`E2E 據點 ${uid()}`, [23.674, 121.428])
  let down = false
  await page.route(TILES, r => down ? FAILS[how](r) : r.fulfill({ contentType: 'image/png', headers: CORS, body: PNG }))
  const r2 = await fakeR2(page)
  await page.goto(`/e/${s.slug}`)
  await page.waitForLoadState('networkidle')
  await expect(credit(page)).toContainText('內政部國土測繪中心')
  const gap = async () => { const [a, b] = await Promise.all([0, 1].map(i => page.locator('.rm-pin').nth(i).boundingBox())); return Math.abs(a!.x - b!.x) }
  const before = await gap()
  await region(page).getByRole('button', { name: title }).click()
  await expect(page.locator('.rm-card')).toContainText(title)
  await page.waitForTimeout(1000) // 平移與其圖磚先完成
  expect(r2).toEqual([])
  down = true
  await region(page).getByRole('button', { name: '放大' }).click()
  await expect(credit(page)).toContainText('OpenStreetMap', SWITCH)
  await expect.poll(async () => Math.abs(await gap() / before - 2)).toBeLessThan(0.05) // 放大一級：標記間距剛好兩倍，沒有回到初始視野
  await expect(page.locator('.rm-card')).toContainText(title)
})

test('據點地圖：國土測繪中心正常時不碰備援；移到沒有圖資的海面也不切換', async ({ page }) => {
  const s = await seed('mapok')
  s.site(`E2E 據點 ${uid()}`, [23.669, 121.423])
  let sea = false, empties = 0
  await page.route(TILES, (r) => { if (sea) { empties++; return FAILS['200 空內容'](r) } return r.fulfill({ contentType: 'image/png', headers: CORS, body: PNG }) })
  const r2 = await fakeR2(page), js: Response[] = []
  page.on('response', (r) => { if (/\.js(\?|$)/.test(r.url())) js.push(r) })
  await page.goto(`/e/${s.slug}`)
  await page.waitForLoadState('networkidle')
  sea = true
  for (let i = 0; i < 6; i++) { await page.locator('.rm canvas').press('ArrowRight'); await page.waitForTimeout(400) }
  expect(empties).toBeGreaterThan(3)
  // 按著地圖拖曳超過 8 秒：移動中不會有 idle，也不可誤判成對方不回應
  const b = (await page.locator('.rm canvas').boundingBox())!, y = b.y + b.height - 60
  await page.mouse.move(b.x + b.width - 30, y); await page.mouse.down()
  for (let i = 1; i <= 24; i++) { await page.mouse.move(b.x + b.width - 30 - i * 25, y); await page.waitForTimeout(400) }
  await page.mouse.up()
  await expect(credit(page)).toContainText('內政部國土測繪中心')
  expect(r2).toEqual([])
  expect((await Promise.all(js.map(r => r.text()))).filter(x => x.includes('magic number for PMTiles'))).toEqual([])
})

test('設定圖釘：切換來源後圖釘與座標不變，仍可拖曳', async ({ page }) => {
  const s = await seed('mappin'), slug = s.site(`E2E 據點 ${uid()}`, [23.669, 121.423])
  await loginBrowser(page.context(), s.owner)
  let down = false
  await page.route(TILES, r => down ? FAILS.連線失敗(r) : r.fulfill({ contentType: 'image/png', headers: CORS, body: PNG }))
  await fakeR2(page)
  await page.goto(`/lists/${sql(`SELECT id FROM wishlists WHERE slug = '${slug}'`)}/edit`)
  const picker = page.getByRole('group', { name: '地圖位置（選填）' }), status = picker.getByRole('status'), pin = picker.locator('.maplibregl-marker')
  await picker.locator('canvas').scrollIntoViewIfNeeded()
  await expect(credit(page)).toContainText('內政部國土測繪中心')
  await picker.locator('canvas').click({ position: { x: 130, y: 120 } })
  await expect(page.getByText('有未儲存的變更', { exact: true })).toBeVisible()
  const placed = await status.innerText()
  down = true
  await picker.getByRole('button', { name: '放大' }).click()
  await expect(credit(page)).toContainText('OpenStreetMap', SWITCH)
  await expect(status).toHaveText(placed)
  await page.waitForTimeout(500) // 縮放動畫結束，圖釘才停在定點
  const b = (await pin.boundingBox())!, x = b.x + b.width / 2, y = b.y + b.height / 2
  await page.mouse.move(x, y); await page.mouse.down(); await page.mouse.move(x + 30, y + 30, { steps: 8 }); await page.mouse.up()
  await expect(status).not.toHaveText(placed)
  await expect(status).toContainText('已設定')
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
