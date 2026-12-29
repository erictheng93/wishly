# 據點座標與事件頁地圖 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 救災據點可選填座標，事件頁以地圖顯示各據點位置與急迫度。

**Architecture:** `wishlists` 加兩個可空欄位，沿用契約既有的 `location` 欄位讀寫。前端用 MapLibre，圖磚來源只由 `utils/mapStyle.ts` 決定：預設國土測繪中心，備援為 R2 上的 PMTiles，失效時自動切換（2026-12-29 負責人改為自動；原計畫為以建置變數切換，以設計規格為準）。

**Tech Stack:** Rust（axum + sqlx）、PostgreSQL 16、Nuxt 4、maplibre-gl 6、pmtiles 4、@protomaps/basemaps 5、Cloudflare R2

**Spec:** `docs/superpowers/specs/2026-12-29-relief-event-map-design.md`

## Global Constraints

- 座標選填；範圍緯度 21.7–26.5、經度 118.0–122.3；只有 `event_id` 有值的據點可設。
- 不用 PostGIS、不接 geocoding、不改 `src-tauri`。
- 地圖失敗時據點列表與認捐不受影響；e2e 與 CI 不連外部圖磚服務。
- 稽核、日誌不得出現座標值。
- 文案五語齊全（zh-Hant、zh-Hans、en、vi、id）；註解用繁體中文；提交不加 Claude 署名。
- 圖示用 `UiIcon`，不用 Unicode 符號當圖示；樣式遵守「紅白實驗室」token。
- 依賴只加 `maplibre-gl`、`pmtiles`、`@protomaps/basemaps`（已在 worktree 安裝，尚未提交）。

## Review Focus

1. 只傳 `lat`、傳字串、`NaN` 字樣或範圍外的座標 → 422 `/location`，不可 500（Task 1）。
2. PATCH 不帶 `location` → 原座標保留；改事件後座標仍在（Task 1）。
3. 多個據點座標完全相同，或只有一個據點 → 縮放不可拉到最大級或出錯（Task 2）。
4. 圖磚全部失敗或沒有 WebGL → 地圖區塊消失，列表仍可點（Task 2）。
5. 拒絕定位或人在國外 → 顯示訊息，原圖釘不變，表單仍可送出（Task 2）。

---

### Task 1: 後端座標欄位與 API

**Files:**
- Create: `db/migrations/0089_site_location.sql`
- Modify: `apps/api/src/wishlists.rs`（`W`、`WCOLS`、`W::json`、`apply_site_fields`、PATCH 的 UPDATE / 稽核 / purge）、`apps/api/src/org_sites.rs`（`NewSite`、`create`）、`apps/api/src/public.rs`（`relief::event`）
- Test: `apps/api/tests/org_sites.rs`、`relief_public.rs`、`org_general_lists.rs`、`org_schema.rs`

**Interfaces:**
- Produces: JSON 欄位 `location: {"lat": f64, "lng": f64} | null`，出現在 `W::json`（取代固定 null）與 `GET /public/relief-events/{slug}` 的 `sites[]`；`POST /orgs/{id}/sites` 與 `PATCH /wishlists/{id}` 接受同一形狀，PATCH 傳 `null` 清除。
- Produces: `wishlists.rs` 的 `pub(crate) fn location(v: &Value) -> R<Option<(f64, f64)>>`（回傳 lat, lng；`null` → `None`），建立與 PATCH 共用。

- [ ] **Step 1:** 寫失敗測試。`org_sites.rs`：`location_set_changed_and_cleared`（建立帶 `{"lat":23.669,"lng":121.423}` → 201 且回傳相同；PATCH 只改 title → 座標不變；PATCH 新座標 → 更新；PATCH `null` → null）、`location_rejects_bad_values`（`{"lat":23.6}`、`{"lat":"23.6","lng":121.4}`、`{"lat":35.6,"lng":139.7}`、`[]`、`"x"` 在 POST 與 PATCH 皆 422，`errors[0].pointer == "/location"`）、`location_requires_manager`（volunteer PATCH → 404，與現有欄位一致）、`location_change_is_audited_without_value`（`audit_logs.diff::text` 不含 `23.669` / `121.423`，且有一筆 `wishlist.shipping_address.update` 為 `{"changed": true}`；值未變時不新增）。`org_general_lists.rs`：公益清單 POST 與 PATCH 帶 `location` 皆 422 `NOT_APPLICABLE`；個人清單 PATCH 亦同。`relief_public.rs`：事件頁 `sites[0].location` 有值與 null 兩種。`org_schema.rs`：直接 SQL 只寫一欄、超出範圍、公益清單寫入，皆違反 CHECK。
- [ ] **Step 2:** 跑這四個測試檔，確認新測試失敗、舊測試通過。
- [ ] **Step 3:** 0089 加 `site_lat`、`site_lng double precision`，CHECK 名為 `wishlists_site_location`，條件為「兩欄同有同無，且有值時 `event_id IS NOT NULL` 並在範圍內」；CHECK 對 NULL 運算結果為 NULL 會放行，條件要寫成不會得到 NULL。
- [ ] **Step 4:** 實作。`apply_site_fields` 的 `SITE` 清單加入 `location`；公益清單在 relief 分支另擋。座標不進 `w_snap`。CDN purge 條件加上座標變更（與 `site_address` 同處）；稽核條件同樣加上座標變更，但座標變更不可觸發改寫 `shipping_addresses`。
- [ ] **Step 5:** 四個測試檔全過；`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`（以 CI 實際指令為準）結束碼為 0。
- [ ] **Step 6:** 提交 `feat(api): 救災據點可設定座標（#200）`。

### Task 2: 前端地圖

**Files:**
- Create: `apps/web/app/utils/mapStyle.ts`、`apps/web/app/utils/loadMap.ts`、`apps/web/app/components/guest/ReliefMap.vue`、`apps/web/app/components/creator/SiteLocationPicker.vue`、`apps/web/tests/mapStyle.test.ts`、`apps/web/e2e/relief-map.spec.ts`
- Modify: `nuxt.config.ts`、`pages/e/[slug].vue`、`pages/orgs/[id]/sites/new.vue`、`pages/lists/[id]/edit.vue`、`utils/relief.ts`、`i18n/locales/*/org.json` 與 `guest.json`、`mocks/server.mjs`（部分 `reliefSites` 加 `location`）、`package.json`、`package-lock.json`、`tests/relief.test.ts`

**Interfaces:**
- Consumes: Task 1 的 `location` 形狀。
- Produces:
  - `runtimeConfig.public.mapTiles`（`NUXT_PUBLIC_MAP_TILES`，預設 `nlsc`；非 `pmtiles` 一律當 `nlsc`）
  - `mapStyle.ts`：`type MapTiles = 'nlsc' | 'pmtiles'`；`nlscLayer(locale: string): 'EMAP01' | 'EMAP8'`；`mapStyle(tiles: MapTiles, locale: string): Promise<StyleSpecification>`；`MAPS_BASE = 'https://media.wishly.tw/maps'`；`PMTILES_FILE = 'taiwan-20261228.pmtiles'`
  - `loadMap.ts`：`loadMapLibre(tiles: MapTiles)` 動態載入 MapLibre（含 CSS）、設定 worker、在 `pmtiles` 模式註冊協定（只註冊一次）
  - `relief.ts`：`type GeoPoint = { lat: number; lng: number }`；`TAIWAN_BOUNDS`；`inTaiwan(p: GeoPoint): boolean`；`topUrgency(needs): 'critical' | 'high' | 'medium' | 'low' | 'none'`（取數量大於 0 的最高級）
  - `<GuestReliefMap :sites>`；`<CreatorSiteLocationPicker v-model>`（`GeoPoint | null`）

**固定值:** NLSC 圖磚 `https://wmts.nlsc.gov.tw/wmts/{layer}/default/GoogleMapsCompatible/{z}/{y}/{x}`，`tileSize` 256、`maxzoom` 19，標示「內政部國土測繪中心」。PMTiles 的 glyphs 為 `{MAPS_BASE}/fonts/{fontstack}/{range}.pbf`、sprite 為 `{MAPS_BASE}/sprites/v4/white`、樣式 `white`（加深路名與道路）、語言 zh-Hant / zh-Hans / en / vi / id，標示連到 OpenStreetMap 與 Protomaps。worker 網址用 `maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url`。

- [ ] **Step 1:** 寫失敗的單元測試：`nlscLayer`（zh-Hant、zh-Hans → `EMAP01`；en、vi、id → `EMAP8`）；`mapStyle('nlsc', …)` 的網址與標示；`mapStyle('pmtiles', …)` 的來源、glyphs、語言；`topUrgency` 五種結果；`inTaiwan` 對花蓮、金門（24.43, 118.32）、馬祖（26.16, 119.95）為真，東京為假。
- [ ] **Step 2:** 確認失敗，實作工具函式，確認通過。
- [ ] **Step 3:** 實作 `ReliefMap.vue`，行為依 spec「事件頁」：接近畫面才載入；`cooperativeGestures`（提示文字走 i18n）；`fitBounds` 設 `maxZoom: 14`；標記為可聚焦的 `<button>`，用 CSS / SVG 畫三角形、圓、方、空心圓，並帶名稱與急迫度的無障礙名稱；點開的小卡以 DOM / `textContent` 組成（**不可用 `setHTML` 插入使用者內容**），連結走 `localizedPath`；圖例與「另有 N 個據點未標示位置」。載入失敗、無 WebGL，或尚未有任何圖磚成功前就收到圖磚錯誤且地圖進入 idle → 整個區塊移除。離開頁面時 `map.remove()`。
- [ ] **Step 4:** 接到 `/e/[slug]`，放在說明與列表之間；沒有任何座標時不渲染。
- [ ] **Step 5:** 實作 `SiteLocationPicker.vue`，行為依 spec「設定位置」；接到 `sites/new.vue`（只限非公益；有值才送 `location`）與 `edit.vue`（只限 `!general`，「儲存位置」呼叫 `patchList({ location })`，封存時停用）。
- [ ] **Step 6:** e2e `relief-map.spec.ts`，以 `page.route` 攔截 `wmts.nlsc.gov.tw` 回 1×1 圖片：(a) 建立據點時按「放在地圖中央」→ 發佈 → 事件頁出現標記 → 小卡連到 `/s/{slug}`；(b) 圖磚全部 `abort` → 地圖區塊消失、列表連結仍可點；(c) 沒有座標的事件不顯示地圖，也不請求圖磚。
- [ ] **Step 7:** `npm run typecheck`、`npm run test:coverage`、`npm run build`、e2e（`relief-map`、`relief-public`、`org-relief`）結束碼皆為 0。事件頁首屏的 JS 不含 maplibre。
- [ ] **Step 8:** 提交 `feat(web): 事件頁據點地圖與圖釘設定（#200）`。

### Task 3: R2 備援圖磚（主代理執行）

- [ ] 存下現有 CORS；`wishly-media/maps/` 上傳 PMTiles、`fonts/`、`sprites/v4/`，皆設 `public, max-age=31536000, immutable`。
- [ ] 套用兩條 CORS 規則（原 `PUT` 規則不變）。
- [ ] 驗證：Range 回 206 且帶 CORS 標頭；`https://wishly.tw` 的 `PUT` 預檢通過、其他來源的 `PUT` 預檢不通過；下載檔的大小與本機一致。

### Task 4: 文件

**Files:** `docs/01-prd.html`、`docs/02-master-user-flow.html`、`docs/03-wireframe-user-journey.html`、`docs/04-data-schema-api-contract.html`、`docs/user-manuals/system-handbook.html`、`docs/deploy-runbook.md`、`docs/deploy-backend-checklist.md`、`README.md`、`CLAUDE.md`

- [ ] 依 spec 更新 D64、FR-24、FR-25 與契約：座標與事件頁地圖已實作；bbox / near、`/relief` 地圖、FR-26 彙總、PostGIS 仍延後。
- [ ] runbook 加「地圖圖磚：切換、更新、還原」；checklist 的 `ORGS_ENABLED` 加「先演練一次圖磚切換」。
- [ ] 提交 `docs: 據點地圖與圖磚切換（#200）`。

### Task 5: 整合驗收（主代理執行）

- [ ] 以真實後端與正式 R2，兩種 `NUXT_PUBLIC_MAP_TILES` 各跑一次事件頁，桌機與手機截圖。
- [ ] 獨立審查整個分支；修正後完整跑後端與前端檢查。
- [ ] 開 PR、更新 #200 的勾選狀態。
