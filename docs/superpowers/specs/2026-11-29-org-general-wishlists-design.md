# 公益組織的一般公益清單（非救災）：設計

日期：2026-11-29

狀態：**草案，待核可**。第 7 節的待決定事項拍板前，第 6 節只有第一期可以開工。

延伸自 `2026-10-27-org-relief-registration-design.md`（下稱「救災規格」）。本文只寫差異；組織申請、審核、成員、許可、事件的規則都沿用救災規格。

## 1. 意圖

**服務對象**：已經通過 Wishly 認證的公益組織，需求是常態性的、跟災害無關。例如育幼院的日常物資、動保團體的飼料和醫療耗材、食物銀行的常態募集。

**現在為何用不了**：組織清單在資料庫和程式裡都等於救災據點。

- CHECK `wishlists_relief_site`：`type='relief'` 若且唯若 `org_id / event_id / permit_id / site_address / site_status` 五欄都有值；非 relief 這五欄必須全是 NULL（`db/migrations/0041_orgs_relief.sql:124-128`）。所以組織清單一定要掛一個救災事件和一張勸募許可。
- 唯一的建立入口 `POST /orgs/{id}/sites` 把 `event_id` 與 `permit_id` 當必填（`apps/api/src/org_sites.rs:115-120`），寫死 `type='relief'`（`org_sites.rs:145-146`）。`POST /wishlists` 拒絕 relief（`wishlists.rs:481-486`），只能建出 `org_id IS NULL` 的個人清單。
- 現在唯一的變通做法是捏造一個「事件」來掛清單。這會污染 `/e` 事件列表，也違反救災規格 §5.3 對事件的定義（地震、颱風、水災、火災、其他，`0041:101`）。

**成功的樣子**：
- 已認證組織的 coordinator 不必選事件，就能建立、發布、暫停、關閉一份常態清單。捐助者的認捐體驗和救災據點一樣（要登入、防超賣、不顯示捐助者姓名）。
- 組織被撤銷認證時，這類清單和救災據點用同一套規則下架與恢復。
- 現有的救災流程、救災測試與 mutant 都不需要改語意。

## 2. 目標、非目標、反目標

**目標**
- 已認證組織可以建立「公益清單」：不掛事件，固定 public。品項是 quantity，眾籌另議（§7-2）。
- 公益清單和救災據點共用擁有權（`can_manage_wishlist`）、組織撤銷與恢復、帳號刪除時的移交、組織稽核和組織主控台。
- 公益清單出現在 `/s/{slug}` 和 `/o/{slug}`，之後再出現在探索頁（§6 第四期）。

**非目標（本版不做）**
- 物資分類 / 緊急度（`category` / `urgency`）用在公益清單上。現有分類是災害取向（`0041:133`）。
- 公益清單之間的彙總頁，或任何類似事件頁的聚合。
- 定期 / 週期性需求（例如每月自動補量）。
- 組織金流、捐款收據（救災規格 §2.2-7 第二段，範圍不變）。
- 永久刪除組織清單：維持現行 422 `NOT_APPLICABLE`（`wishlists.rs:1208-1214`）。

**反目標（就算功能能動也算失敗）**，延續救災規格 §3：
- 未認證或已撤銷組織的公益清單出現在 `/s`、`/o`、探索頁、sitemap，或成為支持品項的目標。
- 公益清單在任何公開回應裡顯示建立者個人的名字或 handle。現在只有 relief 會隱藏建立者（`public.rs:489`），探索頁一律 JOIN `users` 取 `display_name`（`public.rs:182-186`）。
- 組織端看到捐助者身分或捐助明細（D58）。現有主控台只回彙總數字（`org_sites.rs:221`）。
- 眾籌款項以現金流到組織（採購單寄到清單地址，錢不經組織）。
- 公益清單出現在建立者的個人頁、個人儀表板、生日通知、好友動態。這些查詢現在靠 `org_id IS NULL` 排除組織清單，必須維持（見盤點表「不受影響」）。

## 3. 限制

- **1 vCPU VPS**：新增的公開條件要併進原本的那一句 SQL（`LIVE_SITE` 風格的子查詢條件），不可在請求裡多一次往返查組織狀態。`slug` 參數一律 `$1::bpchar`。
- **鎖序**：組織相關的寫入固定 `organizations`（FOR UPDATE / FOR SHARE）→ `wishlists` → `wishlist_items` → `claims`（`org_sites.rs:31`、`wishlists.rs:1099-1100`、`account.rs:340-341`）。公益清單不碰 `relief_events`，所以不新增鎖，只是走既有的前綴。
- **CDN**：`/public/wishlists/{slug}`、`/public/orgs/{slug}`、`/public/wishlists`（探索頁）都會被快取、不可讀 cookie（`public.rs:100`、`public.rs:506`）。公益清單的可見性只能由資料列本身與組織狀態推導。
- **mutant 回歸**：改到鎖或併發 SQL 時，要在 `scripts/mutate.py` 補 mutant，並確認全部 killed。現有 mutant 用原文錨點定位（`scripts/mutate.py:272-297`，錨點必須在函式內唯一），所以改寫被錨定的字串時，要同步更新錨點。
- **既有資料相容**：現有列只有 personal / registry（org 欄位全為 NULL）和 relief（五欄齊全）兩種形狀。新 CHECK 必須讓這兩種形狀照樣通過。`wishlist_type` 新增 enum 值不能在同一個交易裡使用（`0056_support_mode.sql:1`），所以要拆成兩個 migration。 sqlx 每個 migration 檔各自一個交易，比照 0056 / 0057 的拆法。
- **`ORGS_ENABLED`**：production 目前關閉（`config.rs:36-37,237`）。`/api/v1/orgs/*` 等前綴由 `orgs_gate` 在關閉時回 404（`lib.rs:305-332`）。

## 4. 做法比較

### 4.0 淘汰的方案

- **D：組織用成員的個人帳號開個人清單，再掛組織徽章**。不需要改 schema，但擁有權綁在個人身上：成員離職後還管得到清單，帳號刪除時清單不會移交（移交只處理 `org_id IS NOT NULL`，`account.rs:351-357`）。撤銷認證時清單也不會下架。直接違反反目標「組織內容出現在個人頁」（`profiles.rs:284` 只排除 `org_id IS NOT NULL`）。
- **E：另開一張 `org_programs` 表**。認捐、眾籌、SSE、通知、稽核、CDN 全都以 `wishlists` 為中心（例如 `claims.rs:52`、`notify.rs:80-95`），等於重寫一套。

剩下三個方案都以 `wishlists` 列表示公益清單，差別在型別怎麼標示、要不要沿用據點機制。

### 4.1 方案 A：新增清單型別 `type='charity'`

**資料模型**
- `0085`：`ALTER TYPE wishlist_type ADD VALUE 'charity';`
- `0086`：DROP 舊的 `wishlists_relief_site`，用**同名**重建（測試以名稱比對，`tests/org_schema.rs:42-46`），改成三種形狀：

```sql
CHECK (CASE type
  WHEN 'relief'  THEN org_id IS NOT NULL AND event_id IS NOT NULL AND permit_id IS NOT NULL
                      AND site_address IS NOT NULL AND site_status IS NOT NULL
  WHEN 'charity' THEN org_id IS NOT NULL AND event_id IS NULL AND permit_id IS NULL   -- permit 見 §7-1
                      AND site_address IS NOT NULL AND site_status IS NOT NULL
  ELSE org_id IS NULL AND event_id IS NULL AND permit_id IS NULL AND site_address IS NULL AND site_status IS NULL END)
```

  另加 `wishlists_charity_shape CHECK (type <> 'charity' OR (visibility = 'public' AND NOT surprise_mode AND NOT show_claimer_names))`，對應 relief 的 `wishlists_relief_public`、`wishlists_surprise_not_relief`、`wishlists_relief_no_names`（`0041:129`、`0001_mvp.sql:135,138`）。
- `CREATE OR REPLACE FUNCTION wishlists_relief_publish()`：加一個 charity 分支。`status='active' AND site_status='active'` 時只驗組織 verified；觸發條件沿用 `0041:154-161` 的「只在上線、恢復營運、換組織時檢查」。
- `items_relief_shape` 不改：非 relief 品項本來就強制 `category/urgency IS NULL`（`0041:143`），公益清單自動適用「非目標：不用分類」。

**公益清單保留 `site_status` 和 `site_address`**，這是刻意的。`site_status` 讓下面這些既有路徑不改就能用：認捐閘門 `claims::site_gate`（`claims.rs:386-`，非 NULL 才擋）、帳號刪除關閉清單時寫入的 `site_status='closed'`（`account.rs:380`，若 charity 規定 `site_status IS NULL` 會撞 CHECK，帳號刪除整筆失敗）、實收登記把 `site_status` 解碼成非空字串（`org_receipts.rs:87`）、主控台狀態徽章（`pages/orgs/[id]/index.vue:127`）、`/s` 的暫停橫幅（`pages/s/[slug].vue:87,268`）、`enqueue_site_paused`。`site_address` 是公開的收件地址：quantity 品項需要讓捐助者知道寄到哪裡，而個人清單的 `shipping_addresses` 永不對外（`sealed.rs:1`）。這點沿用救災規格 §5.4「組織集散站地址公開、不加密」。

**要改的程式**：見盤點表 §9 中標「A」的列，後端 10 個檔、前端 8 個檔。主要是把「是否為組織清單」的判斷從 `type == "relief"` 拆成兩個述詞：`org_list`（= `org_id IS NOT NULL`，管擁有權、隱藏建立者、地址同步、撤銷）和 `relief`（管事件、許可）。
**鎖序**：不變。上線時 `organizations FOR SHARE → wishlists`，沿用 `relief_publishable` 的前半段（`wishlists.rs:1097-1104`）。撤銷時 `organizations FOR UPDATE → wishlists`，沿用 `org_admin.rs:230`。
**新 mutant**：`charity-publish-org-lock`、`org-revoke-demotes-charity`、`charity-restore-no-permit`、`check-charity-shape`。`check-relief-site` 要從 0041 改指向 0086，否則 0041 的 CHECK 被 DROP 後，這個 mutant 會變成存活（`scripts/mutate.py:146`）。
**公開頁 / CDN**：`/s` 沿用 relief 的 `extend_site`（event、permit 回 null，前端已經用 `v-if` 處理，`pages/s/[slug].vue:250-256`）。`/o` 要加一段公益清單。探索頁第一期要明確排除，第四期再納入（§5.7）。
**救災回歸風險**：低。relief 的 CHECK 分支、trigger 分支、`LIVE_SITE`、事件和許可程式全都不動，只有撤銷 / 恢復的 SQL 從 `type='relief'` 放寬。
**遷移與回滾**：新 CHECK 對既有列恆真。回滾：在沒有 charity 列之前，DROP 新 CHECK、重建舊 CHECK。enum 值留著無害（PG 不支援移除 enum 值）。
**工作量**：中。

### 4.2 方案 B：放寬 relief，讓 `event_id` 可為 NULL（「常態據點」）

**資料模型**：CHECK 的 relief 分支拿掉 `event_id IS NOT NULL`，其餘不變。常態據點照樣要 `permit_id`、`category/urgency`。
**要改的程式**：所有假設 relief 一定有事件的地方都要改。
- `wishlists.rs:836` 和 `wishlists.rs:1089` 的 `w.event_id.ok_or(AppError::NotFound)`：上線、恢復營運會 404。
- 組織公開頁的據點查詢是 `JOIN relief_events e`（inner join，`public.rs:674`），沒有事件的據點會消失，要改 LEFT JOIN，前端 `/o` 也要容忍 `s.event` 為 null（`pages/o/[slug].vue:46`）。
- 恢復認證的判定：`NOT EXISTS (... e.id = w.event_id ...)` 在 NULL 時恆真，會被判成 `event_unavailable`（`org_admin.rs:314`）。
- 探索頁排除 `type <> 'relief'`（`public.rs:191`）會把常態據點也排除，要改成 `event_id IS NOT NULL` 才能納入。
- 品項強制填災害分類（`0041:141`、`wishlists.rs:1904-1936`），常態募集的飼料、尿布只能硬塞 `other`。

**鎖序**：不變，但 `lock_event` 的呼叫點都要改成條件式，現有 mutant `site-event-lock`、`site-fields-org-lock` 的錨點會跟著動（`scripts/mutate.py:83-84`）。
**救災回歸風險**：高。改的全是 relief 的熱路徑（上線、恢復、恢復認證、組織頁）。「relief 一定有事件」這個不變式在測試裡到處被依賴（`tests/relief_*.rs`、`tests/org_*.rs`）。
**工作量**：小到中。前提是 §7-1 選「綁許可」；若不綁，還要把 `permit_id` 也改成可為 NULL，那所有許可相關路徑（`permit_expiry_tick`、`SITE_STATUS_SQL`、`LIVE_SITE`、`paused_reason`）都要加條件，風險和工作量都比 A 大。

### 4.3 方案 C：`org_id` 可以出現在 personal 清單

**資料模型**：CHECK 的 ELSE 分支允許 `org_id` 有值，其餘四欄仍必須是 NULL；另加 CHECK `org_id IS NULL OR type='relief' OR visibility='public'`。不新增 enum。
**要改的程式**：和 A 幾乎一樣多。以 `org_id` 判斷的路徑（`MANAGE` `wishlists.rs:282`、帳號刪除移交 `account.rs:344-381`、通知收件人 `notify.rs:89-92`、主控台列表 `org_sites.rs:211`、`uploads.rs:553`）本來就會涵蓋它。以 `type='relief'` 判斷的路徑（隱藏建立者、撤銷、地址同步）要改。差別在：
- 沒有 `site_status`（ELSE 分支要求 NULL），所以 `account.rs:380` 的 `site_status='closed'` 會撞 CHECK，要改 SQL。「暫停」只能用 `status='closed'` 表達，和個人清單的「結束」混在一起。
- 「這是公益清單」的判斷變成兩欄述詞 `type <> 'relief' AND org_id IS NOT NULL`，到處都要寫對。`type='personal'` 實際上卻屬於組織，和 PRD D58「類型決定行為」不一致（`docs/01-prd.html:87`）。
- 探索頁的類型篩選（`?type=`，`public.rs:108-118`）和後台的類型統計（`admin.rs:934`）分不出公益清單。

**工作量**：和 A 差不多，少一個 enum migration，但多了上面幾個隱性分支。

### 4.4 建議

**採方案 A。** 程式改動量和 C 相當，但公益清單有自己的型別：CHECK 可以直接寫出三種形狀，探索頁篩選和後台分析自然分得開。保留 `site_status` 又讓帳號刪除、認捐閘門、暫停通知不用改。B 的程式碼最少，但動到的全是救災熱路徑，而且只有在「綁許可」時才划算；就算 §7-1 決定綁許可，A 也只要加一個 `permit_id NOT NULL` 分支（見 §7-1），不必讓救災據點失去「一定有事件」這個不變式。

## 5. 方案 A 詳細設計

### 5.1 資料模型

如 §4.1。補充：
- `claim_ttl_hours` 建立時預設 168（我的判斷：常態募集不像救災那麼急，和個人清單的預設 `wishlists.rs:499` 一致；relief 是 48，`org_sites.rs:107`），可以改。
- `owner_id` 照舊存建立者（NOT NULL）。權限一律看 `can_manage_wishlist`（`0041:187-192`），不看 `owner_id`。
- 收件資訊：和 relief 一樣，建立時以 `save_address` 把 `site_address` 和收件人寫進 `shipping_addresses`（`org_sites.rs:156-157`），PATCH `site_address` 時同步（`wishlists.rs:943-962`）。眾籌採購讀的是這張表（`points.rs:473`）。

### 5.2 狀態機

`status` × `site_status`，沿用 relief：

| 動作 | 條件 | 結果 |
|---|---|---|
| 建立 | 組織 verified、角色 ≥ coordinator | `status=draft`、`site_status=active` |
| 上線 | draft → active；組織 verified（應用層 403 `ORG_NOT_VERIFIED`，trigger 是安全網）；至少一個品項（`wishlists.rs:839-871`） | 公開 |
| 暫停 / 恢復 | PATCH `site_status` paused ⇄ active；恢復時重驗組織 | 暫停時不接受新認捐（`SITE_PAUSED`），通知進行中的捐助者 |
| 結束 | `site_status=closed` 或 `status=closed` | 不接受新認捐 |
| 封存 | 沿用一般轉移規則（`wishlists.rs:814-823`） | `/s` 404 |
| 組織被撤銷 | `org_admin::review` 把 active 降為 draft、標 `revoke_paused_at` | 7 天內 `restore` 恢復 |
| 帳號刪除 | 移交給其他 owner / coordinator，沒人可接就 `closed`（`account.rs:351-381`，不改） | |
| 永久刪除 | 不提供（422，`wishlists.rs:1208`，不改） | |

沒有事件，所以不會有「事件下架暫停」（`event_paused_at` 恆為 NULL）。沒有許可（§7-1 預設），所以不會有「許可到期暫停」。`paused_reason` 只會是 `revoked` 或 null（手動）。

### 5.3 與許可的關係

預設（§7-1 選項一）是不綁許可：`permit_id` 必須是 NULL。組織頁本來就公開組織所有有效許可（`public.rs:659-662`），不受影響。`permit_expiry_tick`、`permit_reminder_tick`、許可撤銷（`relief_events.rs:469-527`、`org_admin.rs:416`）都以 `type='relief'` 或 `permit_id` 篩選，自然略過公益清單。

**需要修的地方**：`org_sites::list` 的 `paused_reason` 對所有 `site_status='paused'` 且找不到有效許可的列回 `'permit'`（`org_sites.rs:203-204`）。手動暫停的公益清單會被誤判成「許可失效」，所以要加 `type = 'relief'` 條件。

### 5.4 與組織撤銷 / 恢復的連動

- `org_admin.rs:230`：`type = 'relief'` 改成 `type IN ('relief','charity')`。不能整個拿掉 type 條件，因為未來可能有其他組織型別，應該明確列出。
- `org_admin.rs:83`（staff 看撤銷影響的上線數）和 `reports.rs:287`（檢舉頁的 `live_sites`）同樣放寬。
- `org_admin.rs:309-316`（恢復判定）：候選條件放寬到兩種型別。許可、事件兩個 `NOT EXISTS` 只在 `w.type = 'relief'` 時判定。`mutate.py:33` 的錨點 `"WHERE w.org_id = $1 AND w.type = 'relief' AND w.revoke_paused_at IS NOT NULL"` 要跟著改。
- 撤銷 purge 用的是降級列回傳的 slug（`org_admin.rs:230-234`），放寬後公益清單自動被 purge。

### 5.5 品項規則

- `category` / `urgency`：不用（trigger 已強制 NULL）。前端 `ItemSheet` 以 `relief` prop 控制（`ItemSheet.vue:108`），公益清單傳 false 即可。
- `priority`：沿用個人清單的欄位與顯示（`ItemCard.vue:18` 在沒有 `urgency` 時顯示 high 徽章）。
- crowdfund：待 §7-2。決定之前，`item_create` / `item_update` 對 charity 清單的 `funding_mode='crowdfund'` 回 422 `NOT_APPLICABLE`。
- support 品項：沿用（relief 現在也沒有限制）。公益清單可以被支持，也可以支持別人。被支持時的目標條件見 §5.7。

### 5.6 實收（receipts）

適用。這是 quantity 物資寄到公開地址後組織登記實收的流程，和救災相同。後端改 `org_receipts.rs:89,165` 與 `public.rs:665` 的 `type = 'relief'`。前端放寬 `pages/me/claims.vue:108-110` 的 QR 與參考碼條件（`type === 'relief'`）。放在第三期。

### 5.7 可見性與公開呈現

**固定 public**（CHECK 保證）。PATCH 的 `type / visibility / org_id` 不可改，沿用 `apply_site_fields` 的 `fixed` 檢查（`wishlists.rs:1025-1038`），條件從 `relief` 改成 `org_list`。

**公開條件**：新增 macro `live_org_list!()`，作用和 `LIVE_SITE`（`public.rs:508-517`）相同：

```sql
w.type IN ('relief','charity') AND w.status = 'active' AND w.visibility = 'public' AND w.site_status = 'active'
AND w.deleted_at IS NULL AND w.moderation_status = 'ok'
AND EXISTS (SELECT 1 FROM organizations vo WHERE vo.id = w.org_id AND vo.verification_status = 'verified')
AND (w.type = 'charity' OR NOT EXISTS (SELECT 1 FROM org_permits vp WHERE vp.id = w.permit_id AND (now() AT TIME ZONE 'Asia/Taipei')::date > vp.valid_to))
```

`LIVE_SITE` 保持原樣，給事件頁、事件列表用。

- `/public/wishlists/{slug}`（`public.rs:285-`）：`owner` 在 `org_id` 有值時回 null（目前只看 relief，`public.rs:489`）；`extend_site` 對兩種型別都執行（`public.rs:494`）。render 本身不查組織狀態，靠撤銷時降為 draft（`public.rs:306`），和 relief 相同。 `render` 的 SELECT（`public.rs:295-304`）目前沒有取 `org_id`，要補上欄位，或改用 `type IN ('relief','charity')` 判斷。和 relief 一樣，這個端點不在 `ORGS_PREFIXES` 內（`lib.rs:305-314`）：`ORGS_ENABLED` 關閉時，既有的公益清單照常可以讀到，但關閉時也建不出新的。
- `/public/orgs/{slug}`（`public.rs:649-677`）：`sites` 維持原樣（inner join 事件），另加 `lists` 陣列（`type='charity' AND live_org_list`，欄位 slug / title / site_address / site_status）。和 `sites` 用同一句 SQL 帶回（`jsonb_agg` 子查詢），不多一次往返。快取標頭不變（`s-maxage=10`，不帶 ETag）。
- 探索頁：第一期把 `public.rs:191` 改成 `w.type NOT IN ('relief','charity')`。**這一步必須和上線能力同時合併**，否則公益清單會帶著建立者的個人名字出現在探索頁和 sitemap（`apps/web/server/routes/sitemap.xml.ts` 依探索頁列出清單）。第四期才納入：JOIN `organizations` 改顯示組織名稱與 `/o/` 連結，`?type=charity` 開放篩選，前端 `/explore` 加類型篩選（PRD US 的「可依類型篩選」，`docs/01-prd.html:263`），並把 `public.rs:111` 的 `type=relief`（目前恆回空清單，`tests/explore.rs:98`）一併處理掉。
- 支持品項的目標：`support.rs:11-17` 的 `TARGET_LIVE_SQL` 現在是 `(w.type <> 'relief' OR LIVE_SITE)`，公益清單會落進「一般清單」分支：只驗建立者帳號，不驗組織 verified 和 `site_status`。要改成 `(w.org_id IS NULL OR live_org_list)`。

### 5.8 API 契約變動

| 端點 | 變動 |
|---|---|
| `POST /orgs/{id}/lists`（新，`org_sites.rs`） | body：`title`、`description?`、`site_address`、`recipient_name`、`recipient_phone`、`claim_ttl_hours?`（預設 168）。需要 coordinator 以上與組織 verified（403 `ORG_NOT_VERIFIED`）。回 201 + `Location`，body 同 `GET /wishlists/{id}`。在 `/api/v1/orgs` 前綴下，自動受 `orgs_gate` 管制 |
| `GET /orgs/{id}/sites` | 不改路徑。回應已包含該組織所有 `org_id` 清單（`org_sites.rs:211`），公益清單 `type='charity'`、`event_id/permit_id` 為 null |
| `POST /wishlists` | `type=charity` 回 422 `ENUM`，提示改用上面的端點（比照 `wishlists.rs:481-486`） |
| `PATCH /wishlists/{id}` | charity：接受 `site_status`、`site_address`；`event_id`、`permit_id` 回 422 `NOT_APPLICABLE`；`visibility`、`type`、`org_id` 回 422 `IMMUTABLE`；`show_claimer_names=true`、`surprise_mode=true` 回 422 `NOT_APPLICABLE` |
| `PUT /wishlists/{id}/shipping-address`、`.../from-default` | charity 回 422（比照 relief，`wishlists.rs:1658-1665`），地址改用 PATCH `site_address` |
| `POST /wishlists/{id}/items`、`PATCH /items/{id}` | charity 不接受 `category/urgency`（既有）；crowdfund 依 §7-2 |
| `GET /public/wishlists/{slug}` | charity 的 `owner` 為 null，多出 `org`、`site_address`、`site_status`、`permit:null`、`event:null` |
| `GET /public/orgs/{slug}` | 新增 `lists[]` |
| `GET /public/wishlists` | 第一期排除 charity，第四期納入並接受 `type=charity` |
| `GET /public/status` | 若 §7-4 採用獨立開關，加 `charity_enabled` |
| `POST /orgs/{id}/receipts` | 第三期起接受 charity 品項 |

### 5.9 通知與稽核

- **不新增 kind**。公益清單暫停、撤銷時沿用 `site.paused`，但目前文案寫的是「據點」/「relief site」（`notify.rs:1651-1658`）。我的判斷：`enqueue_site_paused`（`notify.rs:121-135`）的 payload 加 `charity: true`，render 依此改用「清單」的文案。四語都要寫，簡體由 `zhconv` 轉換。`inbox_link` 不變（`/me/claims`）。
- `org.review` 撤銷信說「據點改為草稿」之類的文案要一併檢查（需要確認，`notify.rs:1415-`）。
- D58 不變：不新增「有新捐助」通知；主控台只有彙總。
- **稽核**：建立沿用 action `site.create`，diff 是 `{org_id, type:"charity"}`（`org_sites.rs:158-166`）。不在一年清理清單裡（`ratelimit.rs:200`），會永久保留。PATCH 沿用 `wishlist.update` / `wishlist.archive`，地址只記 `{changed:true}`（`wishlists.rs:950-961`）。`w_snap` 已經包含 `site_status`（`wishlists.rs:228`）。

### 5.10 前端

| 頁面 | 變動 |
|---|---|
| `pages/orgs/[id]/lists/new.vue`（新） | 標題、說明、公開地址、收件人、電話、認捐期限（`TtlPicker`）；成功後導到 `/lists/{id}/edit`。`/orgs/**` 已經是 `ssr:false`（`nuxt.config.ts:50`） |
| `pages/orgs/[id]/index.vue` | 「據點」區塊改成「清單」，兩種型別並列並標示型別。新增「建立公益清單」按鈕。`stale` 只算 relief（`index.vue:28` 對 `permit_id` 為 null 的列會誤判成綁失效許可）。`nextTo`（`:17`）不變 |
| `utils/org.ts:38-42` | `nextSteps` 的「上線」也算 charity。「選定事件」那一步在只有公益清單時要可以略過（我的判斷：有任何 active 清單就算完成） |
| `pages/lists/[id]/edit.vue` | 拆出 `orgList = !!w.org_id`。可見性選擇器、顯示姓名、驚喜、生日通知、`shipping-address` 卡片改看 `orgList`（`:121-129`、`:267`、`:282-285`）；據點卡片（`:256-266`）對 charity 只顯示地址與 `site_status`，不顯示許可選單；實收按鈕（`:247`）第三期起看 `orgList` |
| `components/creator/ItemSheet.vue` | 不改（`relief=false`）。若 §7-2 決定暫不開放眾籌，charity 隱藏 crowdfund 選項（新 prop） |
| `pages/o/[slug].vue` | 新增「常態募集」區塊列出 `org.lists`（`:41-48` 那段假設 `s.event` 存在，不能直接混入） |
| `pages/s/[slug].vue` | 不需要改：組織列、地址、聯絡、許可都已用 `v-if`（`:250-256`），暫停橫幅看 `site_status`（`:87`） |
| `pages/me/claims.vue:108-110` | 第三期：QR / 參考碼條件放寬到 charity |
| `pages/explore.vue` | 第四期：類型標籤（`:9`）與篩選 |
| `utils/analytics.ts:60` | `wishlistType` 加 `charity` |
| `i18n/locales/*/org.json`、`guest.json` | 新文案四語 |

### 5.11 帳號刪除與清單刪除

- 帳號刪除：不改程式。`account.rs:344-381` 以 `org_id IS NOT NULL` 移交與關閉，公益清單有 `site_status`，`site_status='closed'` 合法。要補測試。
- 個人資料清理：`account.rs:141,392-393,413,461-470` 都以 `org_id IS NULL` 只處理個人清單，公益清單的封面與品項圖片不會被清掉（和 relief 相同，符合「屬於組織」）。
- 永久刪除：維持 422。

### 5.12 測試與 mutant 計畫

新增或擴充（`apps/api/tests/`）：
- `org_schema.rs`：charity 三種形狀（缺地址、帶事件、帶許可都被擋；private、surprise、show names 都被擋）；trigger 擋未認證組織上線（raw UPDATE）。
- `org_sites.rs`（或新檔 `org_lists.rs`）：建立權限（volunteer 403、未認證 403）；上線、暫停、恢復、結束；PATCH 不可改欄位；`event_id/permit_id` 422；`paused_reason` 對手動暫停的 charity 回 null；並行撤銷與上線（以 fixture 交易持有組織列鎖，比照現有的 `publish_*` 測試）。
- `org_review.rs` / `org_restore.rs`：撤銷時降級並 purge charity；恢復時 charity 不因沒有許可、事件而被拒。
- `relief_public.rs`：`/s` 不含建立者；`/o` 的 `lists`；探索頁不含 charity（第一期）；支持品項不可指向暫停中或已撤銷組織的公益清單（`support_items.rs`）。
- `account_deletion.rs`：公益清單移交與無人接手時關閉。
- 第三期：`relief_receipts.rs` 對 charity 品項的實收、`claim_id` 綁定、作廢。

mutant（`scripts/mutate.py`）：

| 名稱 | 錨點 | 被哪個測試殺 |
|---|---|---|
| `charity-publish-org-lock` | 公益清單上線檢查的 `FOR SHARE` | 並行撤銷 vs 上線 |
| `org-revoke-demotes-charity` | `org_admin.rs` 降級條件裡的 `'charity'` | 撤銷後公益清單仍為 active |
| `charity-restore-no-permit` | 恢復判定裡 `w.type = 'relief'` 的條件 | 恢復時公益清單被判 `permit_invalid` |
| `check-charity-shape` | 0086 的 `wishlists_charity_shape`（CHECK 型 mutant） | org_schema |
| `support-target-org-live` | `TARGET_LIVE_SQL` 的 `w.org_id IS NULL OR` | 支持已暫停的公益清單 |
| 更新：`check-relief-site` | 改指向 0086 | 既有測試 |
| 更新：`org-restore-paused-only`、`relief-publish-org-lock` | 錨點跟著新 SQL / 函式名 | 既有測試 |

## 6. 分期

每一期都能單獨合併。production 的 `ORGS_ENABLED` 是關的，所以每期都是暗中上線。

**第一期：資料模型與後端安全邊界**（不含前端）
- 範圍：0085 / 0086；`POST /orgs/{id}/lists`；`wishlists.rs` 的 PATCH 分支（不可改欄位、site 欄位、上線檢查、地址同步、暫停通知、purge）；`/s` 隱藏建立者與 `extend_site`；探索頁排除；`TARGET_LIVE_SQL`；撤銷、恢復、`live` 計數；`paused_reason`；crowdfund 先回 422；mutant。
- 驗收：既有 `tests/relief_*`、`tests/org_*` 全綠，不改語意；§5.12 的新測試全綠；`scripts/mutate.sh all` 全數 killed；`cargo fmt --check`、`clippy -D warnings` 通過。用 API 能完成「建立 → 上線 → 暫停 → 恢復 → 結束」，撤銷後 `/s` 404。

**第二期：組織主控台與公開頁**
- 範圍：§5.10 中除了實收和探索頁以外的前端；`/o` 的 `lists`；通知文案的 charity 變體；若 §7-4 要開關，在這期加。
- 驗收：e2e 覆蓋建立到認捐；`npm run typecheck && test:coverage && build` 通過（覆蓋率不低於 baseline）。救災的建立、編輯頁面不受影響。

**第三期：實收（與眾籌，若 §7-2 核可）**
- 範圍：§5.6；若核可眾籌，拿掉 422，前端開放選項。
- 驗收：`relief_receipts.rs` 對 charity 的案例全綠；`receipt-*` mutant 仍然 killed。

**第四期：探索頁納入與類型篩選**
- 範圍：§5.7 探索頁、sitemap、`/explore` 篩選 UI。
- 驗收：探索頁卡片顯示組織而非建立者；`?type=charity` 只回公益清單；已撤銷組織的清單不出現（以 SQL 層測試驗證；邊緣快取殘留依 `public.rs:102` 的既有容忍度）。

**第五期（有條件）：綁許可**：只有 §7-1 選「綁」時才做，見該項。

## 7. 待決定事項（產品負責人）

**7-1 公益清單是否要綁一張有效的勸募許可？**
此項另有非技術前置條件，見救災規格 §7。
- 選項一：不綁（本文預設）。`permit_id` 必須是 NULL；上線只驗組織 verified；不受許可到期影響。後果：第五期不做，第一期最小。
- 選項二：綁，規則和 relief 一樣。CHECK 的 charity 分支改成 `permit_id IS NOT NULL`；上線與恢復要驗許可效期（重用 `relief_publishable` 的後半段，`wishlists.rs:1112-1122`）；`permit_expiry_tick`、`permit_reminder_tick`、許可撤銷、`orgs.rs:864` 的換許可、`SITE_STATUS_SQL` 的到期判斷、`paused_reason` 都要從 `type='relief'` 放寬，`live_org_list` 去掉 `w.type='charity' OR`。後果：約多 8 處 SQL、多 2–3 個 mutant（許可到期暫停、恢復重驗許可）；清單會在許可到期時自動暫停；主控台和編輯頁要沿用許可選單。
- 選項三：選填，有綁才檢查。後果：三種形狀加一個「有許可」的子狀態，每個許可路徑都要處理 NULL，測試矩陣最大。
- 建議：選項一，或選項二。不建議選項三。選項一可以之後升級成選項二（加 NOT NULL 前要先處理既有的 charity 列）；反過來降級很簡單。

**7-2 是否允許眾籌品項？**
此項另有非技術前置條件，見救災規格 §7-2。
- 選項一：允許。技術上沒有障礙：採購單寄到 `shipping_addresses`（同步自 `site_address`），錢不經組織。後果：公益清單會長期存在，pledged 認捐可能跨很多期；清單封存時 `release_pledged`（`wishlists.rs:965-967`）退回點數，和個人清單相同；只是結束（closed）或暫停時不退，pledged 會留到眾籌期限。
- 選項二：先不允許（第一期預設）。後端回 422，前端隱藏選項。後果：之後開放只要刪掉檢查。
- 建議：第一期先選選項二，等救災的眾籌正式上線後再一起開放。

**7-3 捐助者端和個人清單的差異要多大？**
- 選項一：比照救災（本文預設）。不顯示捐助者姓名、不可驚喜、固定 public、清單頁顯示組織而非個人、公開收件地址、認捐預設 168 小時。
- 選項二：比照個人清單。可以顯示捐助者姓名（`show_claimer_names`）。後果：要拿掉 `wishlists_charity_shape` 的 names 條件；組織成員可以從公開頁看到捐助者，和 D58「組織端不顯示捐助者身分」的精神衝突。
- 建議：選項一。

**7-4 `ORGS_ENABLED` 之外要不要獨立的開關？**
- 選項一：不要。公益清單跟著 `ORGS_ENABLED`。後果：組織功能上線時，救災和公益同時開放。
- 選項二：環境變數 `CHARITY_LISTS_ENABLED`（production 預設關）。關閉時 `POST /orgs/{id}/lists` 回 404，`/public/status` 帶旗標讓前端隱藏入口，既有的公益清單照常顯示。後果：約多 20 行程式，可以先只開救災。
- 選項三：每個組織一個旗標，由 staff 開啟（試點用）。後果：多一個欄位、後台端點和 UI。
- 建議：選項二。PRD 要求救災先找夥伴試點（`docs/01-prd.html:178`），兩個功能的上線時間很可能不同。

## 8. 留給實作者決定

- 新端點放在 `org_sites.rs` 還是新模組 `org_lists.rs`（若新增模組，記得接到 `lib.rs::app()`）。
- `relief` / `org_list` 兩個述詞在 `wishlists.rs` 的命名，以及要不要把 `relief_publishable` 拆成 `org_publishable` + `permit_valid`。拆的話要更新 mutant `relief-publish-org-lock` 的函式名。
- `site.paused` 的 charity 文案用 payload 旗標，還是新增一個 kind。新增 kind 要照 CLAUDE.md 的清單改 `KINDS`、`category`、`email_tier`、`docs/notification-policy.md`、四語 render、`inbox_link`。
- 0086 的 ADD CONSTRAINT 要不要先 `NOT VALID` 再 `VALIDATE`（wishlists 表小時無差別）。
- 主控台「清單」區塊的排序與型別標示樣式（依 `assets/tokens.css`）。
- 新文案措辭。

## 9. 盤點表

範圍：`apps/api/src`、`db/migrations`、`apps/web/app`、`scripts/mutate.py` 中 `'relief'`、`"relief"`、`org_id`、`event_id`、`permit_id`、`site_status`、`LIVE_SITE`、`can_manage_wishlist` 的出現處（後端 146 行、前端 181 行，2026-11-29 `origin/main` a0dcc61）。「期」指第 6 節的分期。

### 9.1 需要改

| 檔案:行 | 用途 | 影響 | 期 |
|---|---|---|---|
| `db/migrations/0041_orgs_relief.sql:124-128,152-173` | 五欄 CHECK、上線 trigger | 新 migration 重建 CHECK、擴充 trigger（不改 0041） | 1 |
| `apps/api/src/wishlists.rs:479-486` | 建立時拒 relief | 也拒 charity | 1 |
| `wishlists.rs:582` | 儀表板 `type` 篩選白名單 | 加 charity（儀表板本來就排除組織清單，`:597`） | 1 |
| `wishlists.rs:750,777,943,968-973,985-1003` | `relief` 旗標控制姓名、地址同步、暫停通知、purge | 改用 `org_list` | 1 |
| `wishlists.rs:833-837,878-884` | 上線 / 恢復時 `relief_publishable` + `lock_event` | charity 只驗組織 | 1 |
| `wishlists.rs:1008-1093` | `apply_site_fields` | charity 接受 site 兩欄、拒 event/permit、固定欄位 | 1 |
| `wishlists.rs:1097-1123` | `relief_publishable` | 拆出組織檢查共用 | 1 |
| `wishlists.rs:1658-1665` | `check_address_target` | 條件改 `org_list` | 1 |
| `wishlists.rs` item_create / item_update | 眾籌 | charity 先回 422（§7-2） | 1 |
| `apps/api/src/org_sites.rs:81-181` | 建立據點 | 新增 charity 建立端點 | 1 |
| `org_sites.rs:200-204` | `paused_reason` | `'permit'` 只對 relief 推導 | 1 |
| `apps/api/src/public.rs:191` | 探索頁排除 relief | 也排除 charity（第四期改為納入） | 1 / 4 |
| `public.rs:489,494` | 隱藏建立者、`extend_site` | 套用到 charity | 1 |
| `public.rs:508-517` | `LIVE_SITE` | 新增 `live_org_list!()`，原 macro 不動 | 1 |
| `public.rs:649-677` | 組織公開頁 | 加 `lists` | 2 |
| `public.rs:665` | 組織頁實收總數 | 放寬型別 | 3 |
| `public.rs:108-118` | `?type=` 白名單 | 加 charity | 4 |
| `apps/api/src/support.rs:11-17` | 支持目標條件 | `w.org_id IS NULL OR live_org_list` | 1 |
| `apps/api/src/org_admin.rs:83` | 撤銷影響數 | 放寬型別 | 1 |
| `org_admin.rs:230` | 撤銷降級 | 放寬型別 | 1 |
| `org_admin.rs:309-316,324` | 恢復判定 | 放寬，許可 / 事件檢查限 relief | 1 |
| `apps/api/src/reports.rs:287` | 檢舉頁 `live_sites` | 放寬型別 | 1 |
| `apps/api/src/notify.rs:121-135,1651-1658` | `site.paused` 收件人與文案 | payload 帶型別，文案分支 | 2 |
| `apps/api/src/org_receipts.rs:87-90,163-165` | 實收限 relief | 放寬型別 | 3 |
| `apps/api/src/config.rs`、`lib.rs`、`public.rs`（status） | 功能開關 | 只在 §7-4 選項二時 | 2 |
| `apps/web/app/pages/lists/[id]/edit.vue:30,121-129,247,256-266,267,282-285,310` | relief 模式 | 拆出 `orgList` | 2 |
| `pages/orgs/[id]/index.vue:17,28,121-135` | 主控台據點區 | 兩種型別並列、`stale` 限 relief、建立入口 | 2 |
| `pages/orgs/[id]/lists/new.vue`（新） | 建立頁 | 新增 | 2 |
| `utils/org.ts:37-42` | `nextSteps` | charity 也算上線 | 2 |
| `pages/o/[slug].vue:41-48` | 組織頁據點列表（假設有事件） | 新增 lists 區塊 | 2 |
| `utils/analytics.ts:60` | 類型分組 | 加 charity | 2 |
| `components/creator/ItemSheet.vue` | 眾籌選項 | §7-2 選項二時隱藏 | 2 |
| `pages/me/claims.vue:108-110` | 實收 QR 限 relief | 放寬 | 3 |
| `pages/explore.vue:9` | 類型標籤 | 加 charity、篩選 | 4 |
| `scripts/mutate.py:146` | `check-relief-site` 指向 0041 | 改指 0086 | 1 |
| `scripts/mutate.py:33,81` | 錨點文字 | 隨 SQL / 函式名更新 | 1 |
| `apps/api/src/relief_events.rs:469-527`、`orgs.rs:843-866`、`claims.rs:383` | 許可到期、提醒、換許可、有效狀態 | 只在 §7-1 選項二時放寬 | 5 |

### 9.2 需要確認（現況行為，對公益清單和 relief 一樣，請實作者確認是否接受）

| 檔案:行 | 現況 | 為什麼要確認 |
|---|---|---|
| `public.rs:304` | 公開頁 `JOIN users u ... u.blocked_at IS NULL` 以建立者為準 | 建立者被停權（未刪帳號）時，組織清單 `/s` 回 404；移交只在帳號刪除時發生（`account.rs:351`） |
| `claims.rs:77`、`contributions.rs:214-221` | 認捐時檢查捐助者和 `owner_id`（建立者個人）的封鎖關係、建立者列鎖 | 組織清單的封鎖判斷落在建立者個人身上 |
| `wishlists.rs` PATCH + `error.rs` | relief 帶 `surprise_mode=true` 只靠 DB CHECK 擋，`error.rs` 沒有對 23514 做對應 | 推測會回 500。charity 的 PATCH 要在應用層先回 422（§5.8），relief 可以順手補 |
| `public.rs:111` vs `:191` | `?type=relief` 被接受但恆回空 | 第四期一併整理 |
| `notify.rs:1415-` | `org.review` 撤銷信文案 | 是否提到「據點」 |
| `pages/s/[slug].vue:250-256` | 組織列、地址、許可、事件都以 `v-if` 呈現 | 推測不需要改，第二期以 e2e 確認 |
| `pages/orgs/[id]/sites/[wid]/receipts.vue`、`pages/receive.vue` | 實收頁 | 第三期確認是否有 relief 假設 |

### 9.3 不受影響

| 檔案:行 | 理由 |
|---|---|
| `0041:137-149`（`items_relief_shape`） | 非 relief 品項本來就強制分類為 NULL |
| `0041:187-192`（`can_manage_wishlist`）與呼叫點 `wishlists.rs:282`、`claims.rs:52,575`、`support.rs:32`、`support_requests.rs:88`、`org_sites.rs:3` | 依 `org_id` 判斷，公益清單自動適用 |
| `access.rs` 全檔 | 公益清單固定 public |
| `account.rs:141,344-381,392-393,413,461-470` | 以 `org_id` 區分；`site_status` 有值，關閉 SQL 合法 |
| `birthday.rs:28`、`inspire.rs:72`、`friends.rs:598`、`notify_jobs.rs:18`、`profiles.rs:284`、`onboarding.rs:29` | `org_id IS NULL` 排除組織清單，正是要的行為 |
| `uploads.rs:553-554` | 組織清單圖片在建立者刪帳號後仍算被引用，適用 |
| `notify.rs:80-95`（`enqueue_owner`） | 依 `org_id` 選收件人 |
| `claims.rs:383-395`（`SITE_STATUS_SQL`、`site_gate`） | `permit_id` 為 NULL 時到期判斷不成立；`site_status` 照常擋 |
| `relief_events.rs:164,242,284,348-386,438-443` | 以 `event_id` 篩選，公益清單是 NULL，不會命中 |
| `org_admin.rs:240,306,353,416-446` | 以事件或許可篩選 |
| `public.rs:520-647`（事件頁、事件列表、`extend_site` 內的事件查詢） | 事件為 NULL 時回 null |
| `org_audit.rs` | 依 `org_id` |
| `admin.rs:934` | 依 `type::text` 分組，自動多一類 |
| `0062`、`0063`、`0067`、`0075`、`0080` | 索引與既有資料修補，以 `org_id` / `event_id` 為鍵 |
| `pages/e/**`、`pages/admin/relief-events.vue`、`pages/orgs/[id]/events/**`、`pages/orgs/[id]/sites/new.vue`、`TtlPicker.vue`、`ItemCard.vue`、`useOrgMode.ts`、`pages/org/invite/[token].vue`、`pages/admin/index.vue` | 只處理事件或救災，或與型別無關 |
| `scripts/mutate.py` 其餘 org / relief mutant（`:26-37,51,82-88,98-100`） | 錨點不在這次修改的字串上（實作時以 `mutate.sh all` 確認） |
