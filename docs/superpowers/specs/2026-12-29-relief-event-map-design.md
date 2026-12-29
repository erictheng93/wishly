# 據點座標與事件頁地圖設計（#200）

日期：2026-12-29
狀態：負責人已核可（2026-12-29）
範圍：#200 最後一項（#91 c、PRD D64 的延後項）。同 issue 的「多輪對話、附件、指派」與「未登入者查詢進度」已由 #276 完成。

## 目的

災害發生時，捐助者與志工要能在事件頁看出各據點的位置與急迫度，而不是逐一點開文字地址。地圖是輔助：載不出來時，據點列表與認捐必須完全不受影響。

## 做法比較

| 做法 | 優點 | 代價 | 結果 |
|---|---|---|---|
| Leaflet + 國土測繪中心 | 套件約 43 KB | 換成 Protomaps 向量圖磚時要重寫地圖元件 | 不採用 |
| MapLibre，直接用 Protomaps + R2 | 容量由我們掌握 | 上線前就要完成自架圖磚的樣式驗收 | 備妥，之後切換 |
| **MapLibre，國土測繪中心先上線，R2 備妥可切換** | 兩種圖磚共用同一個元件，切換只換來源 | 國土測繪中心無公開的流量上限或可用性保證 | **負責人選定** |

### 負責人的決定

1. 國土測繪中心先上線，一開始就用 MapLibre。
2. R2 的圖磚檔與 CORS 先備好，**開放組織功能（`ORGS_ENABLED`）前演練一次切換**。
3. 座標選填：沒有座標的據點照常上線，只出現在列表。
4. 不用 PostGIS。
5. Tauri 原生殼這次不處理。
6. 正式 R2 由代理以 wrangler 操作，操作前確認登入帳號（2026-12-29 已確認）。

## 不做

- `/relief` 跨事件地圖、bbox / 附近搜尋、需求彙總端點（FR-26）、離線圖磚。
- 地址轉座標（geocoding）：地址不送第三方。
- 圖磚失敗時自動改用另一來源：切換由營運重新部署。
- 標記叢集、圖磚自動更新排程、快取或代理國土測繪中心的圖磚（官方 FAQ 不允許一般圖層這樣做）。
- 公益清單（`event_id IS NULL`）的座標：沒有事件頁可顯示。
- 原生殼 CSP：殼內圖磚會被擋下，由下述失敗處理隱藏地圖。

## 資料庫（0089）

`wishlists` 加 `site_lat`、`site_lng`（`double precision`，可為 NULL），以一條 CHECK 保證：

- 兩欄同有同無；
- 有值時 `event_id` 必須有值（只有救災據點）；
- 範圍為緯度 21.7–26.5、經度 118.0–122.3，含澎湖、金門、馬祖。

既有資料全為 NULL，不需回填，也不加索引：事件頁以 `event_id` 取出全部據點，沒有空間查詢。日後要做附近搜尋時，再由這兩欄轉成 PostGIS 欄位。

## API

- 欄位沿用契約既有的 `location: { "lat": number, "lng": number } | null`（目前 `W::json` 固定回 null）。
- `POST /orgs/{id}/sites`：選填 `location`。公益清單帶值回 422 `NOT_APPLICABLE`。
- `PATCH /wishlists/{id}`：`location` 可設定，傳 `null` 為清除。個人清單與公益清單回 422 `NOT_APPLICABLE`；缺一欄、非數字或超出範圍回 422，pointer 為 `/location`。權限、`expected_updated_at` 與鎖序都沿用現有 PATCH。
- `GET /public/relief-events/{slug}`：每個 `sites[]` 加 `location`。快取規則不變。座標有變更時，比照地址變更清除據點頁與事件頁的 CDN 快取。
- 稽核不記座標值：座標等同地址，沿用 `wishlist.shipping_address.update` 的 `{changed: true}`；`w_snap` 不加入座標。

## 前端

### 圖磚來源（`utils/mapStyle.ts`）

唯一知道圖磚來源的檔案，依語系與來源回傳 MapLibre style：

| `NUXT_PUBLIC_MAP_TILES` | 來源 | 標示 |
|---|---|---|
| `nlsc`（預設） | WMTS 點陣圖磚。中文介面用 `EMAP01`（灰階），en / vi / id 用 `EMAP8`（英文） | 內政部國土測繪中心 |
| `pmtiles` | `https://media.wishly.tw/maps/` 的 PMTiles，`@protomaps/basemaps` 的 `white` 樣式並加深路名與道路，地名依介面語言 | © OpenStreetMap、Protomaps |

這是建置時變數，與 `NUXT_PUBLIC_API_BASE` 相同；切換方式是改值後重新 `npm run deploy`。`pmtiles` 與 `@protomaps/basemaps` 只在該模式動態載入。

### 事件頁（`ReliefMap.vue`）

```
[事件標題、縣市、日期、說明]
┌──────────────────────────────┐
│   ▲ 花蓮市   ● 吉安          │  地圖：桌機高 420px、手機 320px
│        ┌────────────────┐    │
│        │ 吉安據點       │    │  點標記：名稱、組織、
│        │ 緊急 2・高 1   │    │  缺口數、前往據點
│        │ 前往據點       │    │
│        └────────────────┘    │
│              © 圖資來源      │
└──────────────────────────────┘
▲ 緊急  ● 高  ■ 中  ○ 低或已滿足
[據點卡片列表，照舊]
```

- 至少一個據點有座標才顯示；自動縮放到涵蓋全部標記。
- 只在 client 渲染，捲到附近才載入 MapLibre（約 440 KB gzip），不影響 SSR 與首屏。
- 標記依據點最高的未滿足急迫度區分**形狀與顏色**，並有無障礙名稱，可用鍵盤操作。
- 開啟 MapLibre 的 `cooperativeGestures`，手機單指仍能捲動頁面。
- 部分據點沒有座標時，圖例旁註明「另有 N 個據點未標示位置」。
- WebGL 不支援、套件載入失敗，或第一批圖磚全數失敗：移除整個地圖區塊，列表照舊。

### 設定位置（`SiteLocationPicker.vue`）

用在建立據點與清單編輯頁的據點區塊，兩處都只限救災據點：

- 點地圖放圖釘，可拖曳。
- 「放在地圖中央」按鈕：搭配方向鍵平移，讓鍵盤使用者也能設定。
- 「使用目前位置」：瀏覽器定位；拒絕或超出範圍時顯示訊息。
- 「清除位置」。
- 建立頁隨表單送出；編輯頁按「儲存位置」才 PATCH。未設定時提示「設定後才會出現在事件地圖」。
- 地圖載入失敗時顯示說明，表單仍可送出。

新文案補齊五個語系。編輯頁目前沒有修改地址的介面，所以不做「改地址後提醒確認圖釘」。

## R2

沿用 `wishly-media` 與 `media.wishly.tw`，全部放在 `maps/`：

- `maps/taiwan-20261228.pmtiles`：z0–15，裁切本島與澎湖、金門、馬祖。試算 259 MB，低於 wrangler 單檔 300 MiB 上限。
- `maps/fonts/`、`maps/sprites/`：取自 `protomaps/basemaps-assets`；中文字由瀏覽器以系統字繪製，不必上傳。
- 檔名帶日期，快取設為 immutable；更新時上傳新檔再改檔名，不覆蓋舊檔。

CORS 設定是整份取代，所以**必須保留現有規則**（`https://wishly.tw`、`PUT`、`Content-Type`），再加一條：來源 `*`、方法 `GET` / `HEAD`、允許標頭 `Range` / `If-Match`、公開標頭 `ETag` / `Content-Range` / `Content-Length`。物件本來就公開可讀，來源用 `*` 可讓本機與預覽站直接演練。修改前先存下原設定，改完驗證圖片上傳的預檢請求仍通過。

## 切換演練

步驟寫進 `docs/deploy-runbook.md`，並在 `docs/deploy-backend-checklist.md` 的 `ORGS_ENABLED` 項目列為前置條件：

1. 以 `NUXT_PUBLIC_MAP_TILES=pmtiles` 建置並部署到預覽站。
2. 檢查事件頁：地圖、五語地名、標記、Range 回 206、來源標示。
3. 切回 `nlsc` 再檢查一次，記錄切換所需時間。

本次實作會先在本機以正式 R2 驗證兩種來源；預覽站演練留到開放組織功能前執行。

## 測試與驗收

- 後端：建立 / 修改 / 清除座標、422 各情況、公益與個人清單拒收、volunteer 無權、公開事件頁輸出、稽核不含座標、DB CHECK。
- 前端單元：`mapStyle` 的來源與語系對應、標記急迫度判斷。
- e2e：建立據點時放圖釘 → 上線 → 事件頁出現標記並可前往據點；圖磚全數失敗時列表仍在。圖磚以攔截回應模擬，CI 不連外部服務。
- 人工：花蓮、臺東山區在兩種來源的可辨識度，結果附在 PR。若 Protomaps 難以辨識，回報負責人。
- 不改鎖序，也沒有新的 `FOR UPDATE` / `ON CONFLICT`，不需新增 mutant。
- 文件同步：PRD D64 / FR-24 / FR-25、API 契約、流程與線框的延後標註、系統手冊、CLAUDE.md；#200 勾選完成項目。

## 風險

- 國土測繪中心在災時可能變慢或中斷。地圖隱藏後列表仍可用，營運可切到 R2，但需要一次重新部署。

## 實作前驗證（2026-12-29）

- **正式建置：通過。** `nuxt build`（cloudflare_pages）加 `wrangler pages dev`，MapLibre 6.23.1 對兩種來源都載入到 `idle`、無錯誤。worker 必須以 `import('maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url')` 取得網址再呼叫 `setWorkerUrl`。
- **花蓮、臺東圖資：兩者皆可辨識。** 比對光復、富世、利稻、紅葉與馬遠、嘉蘭一帶。國土測繪中心較完整（巷弄、學校、郵局）；Protomaps 的道路、河川、聚落形狀與地名齊全，足以當備援。
- **樣式：** `grayscale` 太暗、路名難讀；`light` 的大片綠色會干擾標記。採用 `white`，外觀最接近 `EMAP01`。
