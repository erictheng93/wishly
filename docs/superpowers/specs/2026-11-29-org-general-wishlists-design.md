# 公益組織的一般公益清單（非救災）：設計

日期：2026-11-29

狀態：**定案**（決策者已核可方向與 §2 的決定；實作計畫另立）。

延伸自 `2026-10-27-org-relief-registration-design.md`（下稱「救災規格」）。本文只寫差異；組織申請、審核、成員、事件的規則沿用救災規格，許可的部分以 §2 為準。

文中的 `file:line` 都已對照 `main` 6039763（PR #254 合併後）。實作前仍要重新定位，因為這幾個檔案改得很頻繁。

## 1. 意圖

**服務對象**：已通過 Wishly 認證的公益組織，需求是常態的、跟災害無關。例如育幼院的日常物資、動保團體的飼料和醫療耗材、食物銀行的常態募集。這類組織很多沒有勸募許可。

**現在為何用不了**：
- 組織清單在資料庫裡等於救災據點。CHECK `wishlists_relief_site` 規定 `type='relief'` 若且唯若 `org_id / event_id / permit_id / site_address / site_status` 五欄都有值（`db/migrations/0041_orgs_relief.sql:124-128`）。
- 唯一的建立入口 `POST /orgs/{id}/sites` 要求 `event_id` 與 `permit_id`（`apps/api/src/org_sites.rs:118-123`）。
- 組織送審要至少一張許可（`orgs.rs:481-491`），通過審核要一張有效許可（`org_admin.rs:182-196`，409 `PERMIT_REQUIRED`）。
- 唯一的變通是捏造一個「事件」，這會污染 `/e`。

**成功的樣子**：
- 已認證組織的 coordinator 不選事件、不綁許可，就能建立、發布、暫停、關閉一份常態清單。
- 捐助體驗和救災據點相同：要登入、防超賣、不顯示捐助者姓名、顯示組織而非個人。
- 組織被撤銷認證時，公益清單和救災據點用同一套規則下架與恢復。
- 救災據點的既有行為與測試不變。

## 2. 決定

### 2.1 決策者的決定（不可更動）

1. **採方案 B**：不新增型別。公益清單就是 `type='relief'`、屬於組織、`event_id` 與 `permit_id` 皆為 NULL 的清單。`site_address`、`site_status` 照舊必填。理由：要改的地方約為新型別的三分之一；而且漏改時，結果是擋下（404、不列出），不是放行（撤銷後繼續收件、外洩建立者個人名字）。取捨見 §4。
2. **不綁勸募許可**：公益清單的 `permit_id` 為 NULL。
3. **沒有勸募許可的組織也可以通過認證**，由平臺管理員審核。送審與通過時的許可檢查要放寬。這類組織只能開公益清單；開救災據點仍須有效許可，既有檢查不變。前端申請流程的許可改成選填，並說明沒有許可就不能開救災據點。
4. **允許眾籌品項**。只多出收件地址這條線，見 §9。
5. **捐助者端比照救災**：不顯示捐助者姓名、不可驚喜、固定公開、顯示組織而非個人。方案 B 下這些既有約束自動適用，逐條對應見 §8。
6. **獨立功能開關** `CHARITY_LISTS_ENABLED`：production 預設關，dev/test 開，寫法比照 `ORGS_ENABLED`。可以只開救災。
7. **組織被撤銷認證後，據點分享頁維持現狀**（仍回 200、標示未認證），本案不更動。
8. **「組織清單依賴建立者個人帳號」已另案修完**（PR #253、#254，已在 main），見 §16。

### 2.2 設計者的判斷（可被推翻）

- **開關的範圍**（§6）：同時管「建立無事件清單」與「無許可組織可送審、可通過認證」兩件事。若只管前者，在只開救災時會認證出什麼都不能做的組織。`/public/status` 帶出旗標，供前端隱藏入口。
- **`event_id` 與 `permit_id` 綁在一起**：兩者必須同為 NULL 或同為非 NULL（§5.1）。這條約束在資料庫層保證「沒有許可就沒有救災據點」，也讓 `permit_id IS NULL` 可以直接當成「公益清單」的判斷。目前沒有「有事件、沒許可」或「有許可、沒事件」的需求。有許可的組織要開常態清單時，也照樣不綁許可（決定 2）。
- **品項照舊必填 `category` / `urgency`**：不動 trigger `items_relief_shape`（`0041:137-149`），前端 `ItemSheet` 照樣傳 `relief`。現有分類有 `food`、`medical`、`hygiene`、`baby`、`other`，常態物資放得進去；`urgency` 對常態募集也有意義。這樣實收頁、主控台的分類顯示都不用分支。若決策者不要分類，改法是讓 trigger 只在 `event_id IS NOT NULL` 時要求，並同步調整 `wishlists.rs:1907` 的 `apply_relief`。
- **建立入口沿用 `POST /orgs/{id}/sites`**，不新增端點（§7.1）。
- **建立事件要求組織至少有一張已核准的許可**（§7.1 末項）。否則無許可的組織可以建立事件，並以 slug 公開事件頁（`public.rs:589-` 不要求事件下有上線據點）。
- **`site.paused` 不新增 kind**，payload 帶 `general` 旗標切換文案（§7.6）。

## 3. 目標、非目標、反目標

**目標**
- 已認證組織可以建立公益清單：沒有事件、沒有許可、固定公開。品項可以是 quantity 或 crowdfund。
- 公益清單和救災據點共用擁有權（`can_manage_wishlist`）、撤銷與恢復、帳號刪除時的移交、組織稽核、主控台和實收。
- 公益清單出現在 `/s/{slug}` 與組織公開頁 `/o/{slug}`。

**非目標（本版不做）**
- 公益清單進探索頁（第一期不出現；要不要納入見 §11）。
- 公益清單的彙總頁，或任何類似事件頁的聚合。
- 定期或週期性需求（例如每月自動補量）。
- 組織金流、捐款收據（範圍同救災規格 §5.5）。
- 永久刪除組織清單：維持 422 `NOT_APPLICABLE`（`wishlists.rs:1211`）。
- 撤銷後分享頁的行為（決定 7）。

**反目標（就算功能能動也算失敗）**
- 公益清單出現在任何救災事件頁或事件列表（`/e`、`/public/relief-events*`）。
- 建立者個人的名字或 handle 出現在任何公開回應：分享頁、組織頁、探索頁、sitemap、捐助者個人頁、好友動態、支持品項的摘要。
- 無許可的組織開出救災據點，或任何 `event_id` 有值、`permit_id` 為 NULL 的清單存在。
- 組織被撤銷後，公益清單仍是 active、仍可認捐、仍可當支持品項的目標。
- 成員的個人預設收件地址被寫進組織清單，讓採購單寄到個人家。
- 組織端看到捐助者身分或明細（D58）。

## 4. 考慮過的做法

先淘汰兩個：
- **D：成員用個人帳號開個人清單，再掛組織徽章**。擁有權綁在個人身上，撤銷時不下架，帳號刪除時不移交，組織內容還會出現在個人頁。
- **E：另開 `org_programs` 表**。認捐、眾籌、SSE、通知、稽核、CDN 都以 `wishlists` 為中心，等於重寫一套。

剩下三個都以 `wishlists` 列表示公益清單：

| | A：新型別 `type='charity'` | **B：relief 的 event / permit 可為 NULL（採用）** | C：`org_id` 可出現在 personal 清單 |
|---|---|---|---|
| migration | enum + 重建 CHECK + 三條形狀 CHECK + trigger 分支 | 重建 CHECK + 一條配對 CHECK + trigger 的許可檢查條件化 | 放寬 CHECK + 新 CHECK，`site_status` 必須 NULL |
| 後端要改的條件 | 約 27 處、9 個檔 | 約 10 處、6 個檔（不含開關） | 和 A 相當，另加 `site_status` 問題 |
| 漏改的後果 | **放行**：撤銷後仍收件、露出建立者名字、暫停中仍可被支持、個人地址進採購單、500 | 多半是**擋下**：上線或恢復 404、組織頁不列、恢復時停在草稿，測試會先發現 | 放行（同 A） |
| 型別語意 | 清楚，探索篩選、後台統計分得開 | relief 不再保證有事件；後台統計會把公益清單算進 relief | `personal` 實際屬於組織，最混亂 |

**為什麼草案原本建議的 A 被推翻**：草案假設「保留 `site_status` 就能讓暫停通知、撤銷、實收等既有路徑不改就能用」。查證發現，現有程式判斷組織清單時大多寫死 `type = 'relief'`，不是 `org_id IS NOT NULL`。例如撤銷降級 `org_admin.rs:230`、隱藏建立者 `public.rs:489`、探索頁排除 `public.rs:191`、支持目標 `support.rs:13-16`、地址檢查 `wishlists.rs:1662`、上線 trigger `0041:154`。新型別會被這約 27 處靜默略過，而且方向都是放行。查證時用臨時測試實際驗過：撤銷後新認捐回 201、`/s` 回傳建立者名字、暫停中的清單可被支持、PATCH `visibility=private` 回 500。

B 的代價是失去「relief 一定有事件」的不變式，所以本文 §7 逐處列出每個假設事件或許可存在的地方。

## 5. 資料模型

### 5.1 Migration `0085_org_general_lists.sql`

目前最大號是 `0084_system_notices_zh_hans.sql`。單一檔案即可，不涉及 enum，不必拆成兩個 migration。

```sql
-- 公益清單：type='relief'、屬於組織、event_id 與 permit_id 皆為 NULL（spec 2026-11-29-org-general-wishlists-design）
ALTER TABLE wishlists DROP CONSTRAINT wishlists_relief_site,
  ADD CONSTRAINT wishlists_relief_site CHECK (
    (type = 'relief') = (org_id IS NOT NULL AND site_address IS NOT NULL AND site_status IS NOT NULL)
    AND (type = 'relief' OR (org_id IS NULL AND event_id IS NULL AND permit_id IS NULL
                             AND site_address IS NULL AND site_status IS NULL))),
  -- 救災據點必有事件與許可；公益清單兩者皆無。也是「無許可不能開救災據點」的 DB 保證
  ADD CONSTRAINT wishlists_relief_event_permit CHECK ((event_id IS NULL) = (permit_id IS NULL));
```

- 名稱維持 `wishlists_relief_site`，因為 `tests/org_schema.rs:42-46` 以名稱比對。
- 既有資料只有兩種形狀：個人清單（五欄全 NULL）與救災據點（五欄齊全），兩條新約束都成立，所以**不需要回填**。
- 回滾：在沒有公益清單之前，DROP 兩條約束，再重建 0041 的原式。

**上線 trigger**：用 `CREATE OR REPLACE FUNCTION wishlists_relief_publish()` 重寫 `0041:152-171`。觸發條件與「只在上線、恢復營運、換許可、換組織時檢查」那段跳過邏輯不變。只把許可檢查（`0041:165-168`）改成：

```sql
IF NEW.permit_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM org_permits WHERE id = NEW.permit_id AND org_id = NEW.org_id
               AND status = 'approved' AND (now() AT TIME ZONE 'Asia/Taipei')::date BETWEEN valid_from AND valid_to) THEN
```

組織 verified 的檢查對公益清單照樣生效，所以這層安全網不需要新分支。

**不改的約束**（都以 `type='relief'` 判斷，B 下自動適用）：
- `wishlists_relief_public`（`0041:129`）
- `wishlists_surprise_not_relief`（`0001_mvp.sql:135`）
- `wishlists_relief_no_names`（`0001_mvp.sql:138`）
- `items_relief_shape`（`0041:137-149`，見 §2.2）
- `can_manage_wishlist`（`0041:187-192`）

### 5.2 mutant（`scripts/mutate.py`）

| mutant | 動作 | 由哪個測試殺 |
|---|---|---|
| `check-relief-site`（`mutate.py:147`） | **必須**從 `0041_orgs_relief.sql` 改指 `0085`。不改的話，mutant 拿掉 0041 的 CHECK 後，0085 又把它重建，mutant 會存活 | 既有 `org_schema::relief_site_requires_org_event_permit_address_status` |
| `check-relief-event-permit`（新增，CHECK 型） | 0085 的 `wishlists_relief_event_permit` | 新 `org_schema::relief_event_and_permit_are_paired` |
| `org-restore-general-list`（新增） | 拿掉 restore 判定的 `w.permit_id IS NOT NULL AND`（§7.4）。這句 SQL 帶 `FOR UPDATE OF w`，屬於併發相關 SQL | 新 `org_restore::restore_brings_back_general_list` |

mutate 的 CHECK 定位用正則 `\bCONSTRAINT\s+name\s+CHECK\s*\(`（`mutate.py:286`）。0085 裡的 `DROP CONSTRAINT wishlists_relief_site,` 後面接逗號，不會命中，所以 `ADD CONSTRAINT` 那一處是唯一的匹配。

以下既有 mutant 的錨點必須保持原文不變。實作時不要改寫這些字串，`scripts/mutate.sh all` 要全數 killed：
- `relief-publish-org-lock`（`mutate.py:81`，函式名 `relief_publishable` 不改名）
- `site-fields-org-lock`（`:84`）
- `site-event-lock`（`:83`）
- `relief-resume-permit-check`（`:87`）
- `site-status-stale-guard`（`:88`）
- `org-restore-paused-only`（`:33`，該行不動，只改 CASE 內兩行）
- `org-restore-for-update`（`:32`）
- `cdn-org-revoke`（`:29`）
- `receipt-*`（`:99-101`）

## 6. 功能開關

- `config.rs`：新增 `charity_lists_enabled: bool`，緊接在 `orgs_enabled`（`:37`）之後。`Config::dev()` 設 `true`（比照 `:190`）。`from_env` 以 `matches!(var("CHARITY_LISTS_ENABLED").as_deref(), Some("true" | "1"))` 讀取（比照 `:237`）。
- 實際生效值是 `orgs_enabled && charity_lists_enabled`。ORGS 關閉時，`orgs_gate`（`lib.rs:324-332`）本來就讓這些路由回 404。
- 開關管的三件事。關閉時，每件都退回**今天的行為**：

| 位置 | 開啟 | 關閉 |
|---|---|---|
| `org_sites.rs::create` | `event_id` 與 `permit_id` 皆省略 → 建立公益清單 | 既有 422 `REQUIRED /event_id` |
| `orgs.rs:481-491` 送審 | 不要求許可 | 既有 422 `REQUIRED /permits` |
| `org_admin.rs:182-196` 通過 | 不要求有效許可 | 既有 409 `PERMIT_REQUIRED` |

- `/public/status`（`public.rs:45`）加上 `"charity_lists_enabled"`。
- 已存在的公益清單，在開關關閉後照常顯示、編輯、上線、接受捐助。開關只擋「新增」。已通過認證的無許可組織也維持 verified。從開到關之後，這些組織不能再建新清單，這是刻意的取捨：關閉開關不應該讓線上清單消失。
- 測試的 config 是全域單例。開關關閉的案例要放在獨立的 test binary（比照 `tests/report_org_gate.rs:9-13`）。**既有的 `tests/org_review.rs:19,67`（`PERMIT_REQUIRED`）與 `tests/org_apply.rs:110-133`（`/permits`）在開關開啟的 dev config 下會失敗**，要搬進這個 binary，或改成斷言新行為並在新 binary 重驗舊行為。

## 7. 後端逐處清單

「漏改」欄標示方向：**擋**＝功能壞掉、測試會發現；**放**＝安全邊界放行。

### 7.1 建立（`org_sites.rs`、`relief_events.rs`）

| 位置 | 現在 | 改成 | 漏改 |
|---|---|---|---|
| `org_sites.rs:118-123` | `event_id`、`permit_id` 必填 | 兩者皆省略且開關開 → 公益清單；只省略其一，照舊回該欄 REQUIRED | 擋（無法建立） |
| `org_sites.rs:130-148` | 驗許可屬本組織且 approved，`lock_event` | 公益清單跳過這兩步。救災分支原封不動，所以「無許可組織不能開救災據點」由這段既有檢查加上 §5.1 的 CHECK 保證 | — |
| `org_sites.rs:151-157` | INSERT 寫死 `'relief'`，event / permit 以 `$7`、`$8` 綁定 | 不改 SQL，綁定 `Option<Uuid>` | — |
| `org_sites.rs:154` | 上限 `org_id=$6 AND site_status <> 'closed'` | 不改。公益清單與據點共用 200 的上限 | — |
| `org_sites.rs:175` | `save_address` 寫 `shipping_addresses` | 不改，公益清單也要寫（眾籌採購用，§9） | 擋（眾籌清單無法上線） |
| `org_sites.rs:176-184` | 稽核 `site.create`，diff 帶 event / permit | 不改，公益清單兩欄為 null | — |
| `org_sites.rs:110` | `claim_ttl_hours` 預設 48 | 不改，前端可以帶值 | — |
| `relief_events.rs:101-115` | 建立事件只驗組織 verified | 同一句查詢加上「組織至少有一張有效的 approved 許可（approved 且今天在效期內）」，否則 409 `PERMIT_REQUIRED`（§2.2 判斷） | 無許可組織可建事件頁 |

建立公益清單須組織已通過認證（`verified`），否則 403 `ORG_NOT_VERIFIED`（第一期驗收時補上的檢查，救災據點本來就有）。

`POST /wishlists` 對 `type=relief` 本來就回 422（`wishlists.rs:479-486`），不用改。

### 7.2 PATCH `/wishlists/{id}`（`wishlists.rs`）

`relief = w.ty == "relief"`（`:750`）對公益清單為真，所以下列已經適用、不用改：
- 姓名 422（`:777-783`）
- 固定欄位 `type / visibility / org_id` 422 `IMMUTABLE`（`:1025-1039`）
- 地址同步到 `shipping_addresses`（`:943-964`）
- 暫停 / 結束通知（`:969-974`）
- 重開時換掉已停權的建立者（`:887`、`:905-906`）
- 生日通知排除（`:933`）

要改的：

| 位置 | 現在 | 改成 | 漏改 |
|---|---|---|---|
| `:833-837` 上線 | `relief_publishable`，接著 `lock_event(w.event_id.ok_or(NotFound))` | `if let Some(e) = w.event_id { lock_event(e) }` | 擋（公益清單上線 404） |
| `:1097-1124` `relief_publishable` | 組織 FOR SHARE → verified；許可 EXISTS（`:1112-1122`），permit 為 NULL 時恆假 → 409 `PERMIT_INVALID` | 許可檢查只在 `w.permit_id.is_some()` 時做。函式名與組織那句 SQL 原文不變（mutant 錨點） | 擋（上線、恢復都 409） |
| `:878-885` 已上線後換許可 / 恢復營運 | 呼叫 `relief_publishable` | 不改（隨上一列生效） | — |
| `:1065-1081` `permit_id` | 驗屬於本組織後寫入 | 若 `w.event_id.is_none()`，回 422 `NOT_APPLICABLE /permit_id` | 500（撞配對 CHECK） |
| `:1082-1092` `event_id` / 恢復營運 | `new_event.is_some() \|\| resuming` → 組織 FOR SHARE → `new_event.or(w.event_id).ok_or(NotFound)` → `lock_event` | 公益清單帶 `event_id` 回 422 `NOT_APPLICABLE /event_id`。恢復營運時仍取組織 FOR SHARE，但 `w.event_id` 為 None 時不鎖事件 | 擋（恢復營運 404）；帶 event_id 則 500 |
| `:988-1003` purge | 清單與事件頁；事件清單為空時仍查一次 `relief_events` | 不改（行為正確）。可以順手在 `evs` 為空時略過那次查詢 | — |
| `:1662-1668` `check_address_target` | `w.ty == "relief"` → 422 | 不改。PUT（`:1683`）與 from-default（`:1621`）都會擋下公益清單 | — |

### 7.3 審核與送審（`orgs.rs`、`org_admin.rs`）

| 位置 | 現在 | 改成 |
|---|---|---|
| `orgs.rs:481-491` | 送審時 `count(org_permits) == 0` → 422 `/permits` | 開關開啟時略過 |
| `org_admin.rs:182-196` | 通過時要求一張有效許可 | 開關開啟時略過。許可仍可在通過後追加（`orgs.rs:554-555` 已允許 verified 組織上傳許可） |

### 7.4 撤銷與恢復（`org_admin.rs`）

| 位置 | 現在 | 公益清單的實際行為 | 改成 |
|---|---|---|---|
| `:83` 撤銷影響數 | `type='relief' AND status='active'` | 已計入 | 不改 |
| `:230` 撤銷降級 | `type='relief' AND org_id=$1 AND status='active'` → draft，並標 `revoke_paused_at` | 已涵蓋 | 不改 |
| `:231-232` 撤銷通知 | `enqueue_site_paused(down)` | 已涵蓋 | 不改（文案見 §7.6） |
| `:239-240` 撤銷時要 purge 的事件 slug | `JOIN relief_events ON e.id = w.event_id` | NULL 不命中，正確 | 不改 |
| `:306` restore 鎖事件 | `relief_events WHERE id IN (SELECT event_id ...)` | NULL 不進 IN，不鎖，正確 | 不改 |
| `:312-313` 許可判定 | `NOT EXISTS (... p.id = w.permit_id ...)` → `permit_invalid` | NULL 讓 NOT EXISTS 恆真 → **永遠判成 `permit_invalid`，停在草稿** | `WHEN w.permit_id IS NOT NULL AND NOT EXISTS ...` |
| `:314` 事件判定 | `NOT EXISTS (... e.id = w.event_id ...)` → `event_unavailable` | 同上 | `WHEN w.event_id IS NOT NULL AND NOT EXISTS ...` |
| `:316` 候選 | `w.type='relief' AND revoke_paused_at IS NOT NULL ... FOR UPDATE OF w` | 已涵蓋 | 不改（mutant 錨點） |
| `:353` restore 要 purge 的事件 | `JOIN relief_events` | 正確 | 不改 |
| `:416-419` 撤銷許可 | `permit_id=$1 AND type='relief'` | NULL 不命中 | 不改 |

`:312-314` 漏改是擋下，但它是靜默的：staff 看到 `skipped: permit_invalid`，清單永遠停在草稿，沒有其他提示。所以這裡另加 mutant。

`reports.rs:287` 的 `live_sites` 同樣以 `type='relief'` 計數，已涵蓋。

### 7.5 背景工作與事件（`relief_events.rs`、`orgs.rs`、`claims.rs`）

讀程式確認，以下對 NULL 的 event / permit 都不會誤動：

| 位置 | 條件 | 公益清單 |
|---|---|---|
| `relief_events.rs:471-499` `permit_expiry_tick` | `pm.id = w.permit_id`（JOIN） | 不命中，不會被暫停 |
| `relief_events.rs:504-` `permit_reminder_tick` | `EXISTS (w.permit_id = pm.id ...)` | 不命中，所以無許可組織不會收到提醒 |
| `relief_events.rs:350,362,374,388,440,445` 事件下架 / 取消下架 | `event_id = $1` | 不命中 |
| `relief_events.rs:244,286` 編輯事件、合併 | `event_id = $1` | 不命中 |
| `relief_events.rs:166` 組織的事件列表 | `w.event_id = relief_events.id` | 不命中 |
| `orgs.rs:864-866` 換許可 | `old.id = w.permit_id`（FROM 子句 JOIN） | 不命中 |
| `claims.rs:383` `SITE_STATUS_SQL` | 許可過期的 `EXISTS` 在 permit 為 NULL 時恆假，回 `site_status` | 照常以 `site_status` 擋 |
| `claims.rs:387-399` `site_gate` | paused / closed → 409 | 照常 |

### 7.6 公開面、通知與其他

| 位置 | 現在 | 公益清單 | 改成 |
|---|---|---|---|
| `public.rs:303-304` render | `(w.org_id IS NOT NULL OR u.blocked_at IS NULL)`（#253） | 不受建立者停權影響 | 不改 |
| `public.rs:489` owner | `type == "relief"` → null | 不露出建立者 | 不改 |
| `public.rs:494-496` `extend_site` | relief 才呼叫 | 會呼叫。`permit` 走 LEFT JOIN，回 null（`:541`）；事件查詢是 `fetch_optional`，回 null（`:546-553`） | 不改 |
| `public.rs:508-517` `LIVE_SITE` | 許可過期的 NOT EXISTS 在 permit 為 NULL 時恆真 | 視為上線 | 不改 |
| `public.rs:577` 事件列表、`:636` 事件頁 | `w.event_id = ... AND LIVE_SITE` | 不會出現（反目標） | 不改 |
| `public.rs:671-675` 組織頁 `sites` | `JOIN relief_events`（inner） | 被排除 | 同一句查詢改成回 `{sites, lists}` 兩個 `jsonb_agg` 子查詢。`sites` 條件不變；`lists` 取 `w.org_id = $1 AND w.event_id IS NULL AND {LIVE_SITE}`，欄位為 slug、title、site_address、site_status。不多一次往返，快取標頭不變 |
| `public.rs:664-665` 組織頁 `received_qty` | `type='relief'` | 已計入 | 不改 |
| `public.rs:191` 探索頁 | `w.type <> 'relief'` | 排除 | 第四期已改：`(w.type <> 'relief' OR (w.event_id IS NULL AND LIVE_SITE))`，見 §11 |
| `public.rs:45` status | — | — | 加 `charity_lists_enabled` |
| `support.rs:11-17` `TARGET_LIVE_SQL` | `(w.type <> 'relief' OR LIVE_SITE)` | 走 `LIVE_SITE`，會驗組織 verified 與 `site_status` | 不改 |
| `org_receipts.rs:86-91,163-166` | `w.type='relief' AND w.org_id=$2` | 可登記實收、可列表 | 不改 |
| `org_sites.rs:218-223` `paused_reason` | 手動暫停時，許可的 NOT EXISTS 恆真 → `'permit'` | 手動暫停會被標成「許可失效」 | `WHEN wishlists.permit_id IS NOT NULL AND NOT EXISTS ...` |
| `notify.rs:121-135` `enqueue_site_paused` | payload 只有 `wishlist_id` | 會發 | 同一句 INSERT JOIN `wishlists`，payload 加 `'general', w.event_id IS NULL` |
| `notify.rs:1651-1658` `site.paused` 文案 | 「據點」/ "relief site" | 用詞不對 | `payload["general"]` 為真時改說「清單」。四語都要寫（zh-Hant / en / vi / id），簡體由 `zhconv` 轉。kind、`category`、`email_tier`、`inbox_link` 都不變 |
| `notify.rs:1356,1389,1408,1812,1827` 許可 / 事件文案 | 只發給有許可或事件的據點 | 不會發 | 不改 |
| `account.rs:343-388` | 全部以 `org_id` 判斷；無人可接時寫 `site_status='closed'` | 適用，CHECK 合法 | 不改 |
| `account.rs:141,384-385,405,453,458,462` | `org_id IS NULL` | 不碰組織清單 | 不改 |
| `admin.rs:943` 後台類型統計 | `GROUP BY type::text` | 算進 relief | 不改。已知限制：後台分不出公益清單 |

## 8. 捐助者端的約束（決定 5）

| 要求 | 由什麼保證 |
|---|---|
| 不顯示捐助者姓名 | CHECK `wishlists_relief_no_names`（`0001_mvp.sql:138`）；PATCH 422（`wishlists.rs:777-783`）；建立時 INSERT 不帶該欄，預設 false |
| 不可驚喜 | CHECK `wishlists_surprise_not_relief`（`0001_mvp.sql:135`）。應用層目前沒有 422，見 §10 |
| 固定公開 | CHECK `wishlists_relief_public`（`0041:129`）；PATCH `visibility` 422 `IMMUTABLE`（`wishlists.rs:1025-1039`）；建立時寫死 `'public'`（`org_sites.rs:153`） |
| 顯示組織而非個人 | 分享頁 `owner` 為 null、帶 `org`（`public.rs:489,494`）；捐助者個人頁與好友動態以 `org_id` 改帶組織（`profiles.rs`、`friends.rs`，#253）；支持品項摘要 `COALESCE(組織名, 個人名)`（`support.rs:57`、`:122`）；探索頁同樣以 `owner: null` + `org: {name, slug}` 呈現（第四期，`public.rs::explore_body`） |
| 不進個人頁、儀表板、生日、好友動態 | `org_id IS NULL` 過濾：`profiles.rs:286`、`wishlists.rs:597`、`birthday.rs:28`、`friends.rs:598`、`notify_jobs.rs:18`、`onboarding.rs:29` |

## 9. 眾籌（決定 4）

贊助、達標採購、退款完全不依賴事件、許可或 `owner_id`：
- 贊助的鎖序是 wishlists FOR SHARE → 錢包 → 品項 → contributions，沒有一步碰 `relief_events`。
- 採購讀 `shipping_addresses`（`points.rs:473`）。

所以要做的只有收件地址這條線：

1. **建立時寫入收件地址**：`org_sites.rs:175` 的 `save_address`，公益清單不可省略。沒寫的話，含眾籌品項的清單無法上線（`wishlists.rs:845-852` 回 409），達標後也無法建採購單。
2. **PATCH `site_address` 同步**：`wishlists.rs:943` 以 `relief` 判斷，已涵蓋。
3. **擋掉個人地址**：`check_address_target`（`wishlists.rs:1662`）以 `type='relief'` 判斷，PUT 與 from-default 都會回 422。這是方案 B 下自動成立的，但要有測試保護（§14）。
4. **測試**：比照 `tests/relief_items.rs` 的 `relief_crowdfund_funds_and_orders_to_site_address`，補一支公益清單版本：達標後 `purchase_orders.shipping_address_snapshot` 等於 `site_address`。

已知限制（和救災據點相同）：
- 收件人與電話可經 `PATCH /wishlists/{id}` 的 `recipient_name`（1–50 字）/ `recipient_phone`（6–20 字）修改（選填，只更新有帶的欄位，與 `site_address` 同一句 UPDATE；PUT 仍被擋，個人清單帶這兩欄 422 `NOT_APPLICABLE`）。已建立的採購單快照不追改，只影響之後建立的採購單。
- 暫停或結束不退 pledged，只有封存才退（`wishlists.rs:966-968`）。公益清單是長期清單，pledged 可能留到 `funding_deadline`。這兩點要寫進產品說明。

## 10. 順手修：relief PATCH `surprise_mode=true` 回 500（第一期）

`wishlists.rs:796-801` 對 relief 沒有擋 `surprise_mode`。帶未來的 `event_date` 時，應用層全數通過，UPDATE 撞 `wishlists_surprise_not_relief`（23514），`error.rs:145-151` 把它回成 500。查證時已實測。

修法：在 `:796` 的分支內比照 `:777-783`，`relief && v` 時回 422 `NOT_APPLICABLE /surprise_mode`。

## 11. 探索頁

第一期的行為：探索頁以 `w.type <> 'relief'` 排除救災清單，公益清單因此自動不出現。

**第四期已實作**（公益清單進探索頁）：
- 條件：`(w.type <> 'relief' OR (w.event_id IS NULL AND {LIVE_SITE}))`。`LIVE_SITE` 的許可 NOT EXISTS 在 `permit_id` 為 NULL 時恆真，公益清單視為上線，直接重用。救災據點（有事件）仍只走 `/public/relief-events`。
- 建立者帳號：`(w.org_id IS NOT NULL OR (o.deleted_at IS NULL AND o.blocked_at IS NULL))`，與分享頁一致，建立者被停權或刪帳號不影響組織清單。
- 卡片：同一句 SQL `LEFT JOIN organizations`，組織清單的 `owner` 為 null（SQL 內即以 `CASE WHEN w.org_id IS NULL` 擋掉建立者姓名與 handle），改帶 `org: {name, slug}`；個人清單 `org` 為 null。
- `?type=relief` 本來就在白名單，現在意思是「只看公益清單」；回應中組織清單的 `type` 仍是 `relief`。
- `ORGS_ENABLED` 關閉時 `/public/wishlists/{slug}` 不受 `orgs_gate` 管（只管 `/public/orgs`、`/public/relief-events` 等），所以探索頁不擋；前端在開關關閉時隱藏「公益清單」篩選，且卡片上的組織名不連到 `/o/{slug}`（該路由會 404）。`CHARITY_LISTS_ENABLED` 只管新建，探索頁不看。
- 快取：程序內 10 秒 + CDN `s-maxage=10`、鍵 `(page, type)` 不需改；組織被撤銷、清單暫停後最多約 10 秒（CDN 加 `stale-while-revalidate=60` 時最長約 70 秒）從探索頁消失，沿用個人清單下線的同一套，不另做 purge。
- sitemap：依探索頁的 `item_count >= INDEX_MIN_ITEMS` 取 `/s/` 網址，與 `/s/[slug]` 的 noindex 判斷（非支持品項數 < 3）同口徑，公益清單自動收錄，不需改。
- 前端：`/explore` 在 `ORGS_ENABLED` 開啟時多一排篩選（全部 / 公益清單），組織清單卡片顯示「由 {組織名}」並連到 `/o/{slug}`。

## 12. 前端

對外稱呼一律用「公益清單」。程式註解要說明：本案之後 `type='relief'` 的意思是「組織清單」，`event_id` 有值才是救災據點。

| 頁面 | 變動 |
|---|---|
| `composables/` | 比照 `useOrgsEnabled.ts` 讀 `/public/status` 的 `charity_lists_enabled` |
| `pages/orgs/[id]/sites/new.vue` | 加「公益清單」模式（例如 `?general=1`）：隱藏事件與許可選單（`:44,48`），送出時不帶兩欄。我的判斷是沿用這一頁，不另開新頁 |
| `pages/orgs/[id]/index.vue` | 據點區（`:119-138`）列出兩種，公益清單標示類型。開關開啟時加「建立公益清單」按鈕（`:121` 旁）。`stale`（`:28`）要排除 `permit_id` 為 null 的列，否則公益清單永遠算「綁著失效許可」 |
| `utils/org.ts:38-44` `nextSteps` | 沒有有效許可的組織，略過「選定事件」這一步 |
| `pages/lists/[id]/edit.vue` | 據點卡片的許可選單（`:245-248`）只在 `w.event_id` 有值時顯示。`site_status` 與地址照常。其餘以 `relief` 隱藏的設定（`:107-115,253,268-271`）本來就適用 |
| `pages/o/[slug].vue` | `:41-48` 假設 `s.event` 存在，不能混入。新增一個區塊列出 `org.lists` |
| `pages/s/[slug].vue` | 不改：組織、聯絡、許可、事件都以 `v-if` 顯示（`:249-256`），暫停橫幅看 `site_status`（`:87,268`），OG 標題用 `owner ?? org`（`:69`）。以 e2e 確認 |
| `pages/me/claims.vue:108-109` | 不改（看 `type === 'relief'`，QR 與參考碼照常） |
| `pages/org/apply.vue` + `utils/org.ts` | 許可改選填：`permitStepError`（`utils/org.ts:30-34`）只要求登記證；`stepOf`（`:15-21`）不再要求 `permit` 文件與許可。第 3 步加說明：沒有許可就不能開救災據點。開關關閉時維持必填 |
| `pages/admin/orgs.vue` | 組織沒有有效許可時顯示提示「通過後只能開公益清單」（`:157-158` 附近） |

i18n 五語系（`i18n/locales/{zh-Hant,zh-Hans,en,vi,id}/`）要新增的 key 類別：
- `org.json`：公益清單名稱與類型標籤、建立表單、主控台按鈕與空狀態、申請頁許可選填的說明、admin 的無許可提示。
- `guest.json`：組織頁的「公益清單」區塊標題與空狀態。
- `errors.json`：`PERMIT_REQUIRED` 現在的文案寫「才能通過審核」，事件建立也會用到，要改成中性說法。

## 13. 分期

每期都可以獨立合併。production 的 `ORGS_ENABLED` 是關的，`CHARITY_LISTS_ENABLED` 也預設關，所以合併後不影響線上。

### 第一期：資料模型、後端、開關、測試（不含前端）

範圍：§5、§6、§7、§10、§5.2 的 mutant。

驗收：
- `tests/relief_*`、`tests/org_*` 全綠。只有 §6 指出的三個許可測試搬到開關關閉的 binary，其餘不改語意。
- §14 的第一期測試全綠。
- `scripts/mutate.sh all` 全數 killed，還原後 SHA 一致。
- `cargo fmt --check`、`cargo clippy -D warnings` 通過。

### 第二期：主控台與公開頁

範圍：§12 中除了申請流程、admin 提示以外的項目；組織頁的 `lists` 區塊。

驗收：
- e2e：建立公益清單 → 加品項 → 上線 → 訪客在 `/o/{slug}` 看到 → 登入認捐 → 主控台暫停 → `/s` 顯示暫停橫幅。
- e2e：救災據點的建立與編輯頁面不變（既有 `apps/web/e2e/org-relief.spec.ts` 全綠）。
- 單元測試：`stale` 不含公益清單；`nextSteps` 在沒有許可時略過事件。
- `npm run typecheck && npm run test:coverage && npm run build` 通過，覆蓋率不低於 baseline。

### 第三期：申請流程許可選填

範圍：§12 的 `apply.vue`、`utils/org.ts` 的 `stepOf` / `permitStepError`、admin 提示、`PERMIT_REQUIRED` 文案。

驗收：
- 單元測試：開關開啟時，沒有許可也可以進第 4 步；開關關閉時維持必填。
- e2e：無許可組織送審 → staff 通過 → 主控台只看得到「建立公益清單」。

### 第四期（已實作）：探索頁

見 §11。

## 14. 測試清單（第一期）

「漏改會放行」的每個點都要有一個測試。

**schema（`org_schema.rs`）**
- `relief_event_and_permit_are_paired`：有事件無許可、有許可無事件都被 `wishlists_relief_event_permit` 擋下。公益清單形狀可以插入。
- 公益清單 raw UPDATE 上線：組織未認證時被 trigger 擋；已認證時通過。
- 既有 `relief_cannot_go_active_unless_verified_and_permit_valid` 不變。

**建立與開關（`org_sites.rs`；開關關閉的案例另開 `tests/charity_lists_disabled.rs`）**
- 無許可組織建立救災據點：422 `REQUIRED /permit_id`；帶別組織的許可：422 `INVALID`。
- 公益清單建立：volunteer 403；寫入 `shipping_addresses`；稽核 diff 的 event / permit 為 null。
- 開關關閉：公益清單建立回 422 `REQUIRED /event_id`；無許可組織送審回 422 `/permits`、通過回 409 `PERMIT_REQUIRED`（自既有測試搬入）。
- ORGS 關閉：`POST /orgs/{id}/sites` 回 404。
- 開關開啟：無許可組織可送審、可通過。
- 無有效許可（無許可或只剩過期許可）的組織建立事件：409 `PERMIT_REQUIRED`。

**PATCH**
- 公益清單上線、暫停、恢復、結束都成功，不會 404 或 409。
- 公益清單帶 `event_id` 或 `permit_id`：422 `NOT_APPLICABLE`。
- 公益清單帶 `visibility=private`、`show_claimer_names=true`、`surprise_mode=true`：都是 422，不是 500。
- 救災據點帶 `surprise_mode=true` 與未來的 `event_date`：422（§10 的回歸）。
- 公益清單 `PUT shipping-address` 與 `from-default`：422。
- 並行撤銷 vs 公益清單上線：以 fixture 交易持有組織列鎖，比照 `publish_waits_on_org_lock_then_sees_revocation`。

**撤銷與恢復（`org_review.rs`、`org_restore.rs`）**
- 撤銷後公益清單變草稿並被 purge；之後認捐 404 或 409，不是 201。
- `restore_brings_back_general_list`：恢復後公益清單回到 active，`skipped` 為空。
- 混合組織（救災據點綁失效許可 + 公益清單）：據點 `permit_invalid`，公益清單恢復。

**公開面（`relief_public.rs`、`support_items.rs`、`org_site_creator_independence.rs`）**
- `/s` 的 `owner` 為 null，`org` 有值，`event` 與 `permit` 為 null。回應全文不含建立者的 `display_name` 與 handle。
- `/o` 的 `lists` 含公益清單，`sites` 不含。
- 事件頁與事件列表不含公益清單。
- 探索頁不含公益清單。
- 暫停中或已撤銷組織的公益清單不能當支持品項的目標。
- 捐助者個人頁、好友動態對公益清單帶組織，不帶建立者。

**其他**
- 手動暫停的公益清單 `paused_reason` 為 null。
- `permit_expiry_tick` 不動公益清單。
- `site.paused` 對公益清單 render 出「清單」文案；五種 Lang 的單元測試。
- 帳號刪除：公益清單移交；無人可接時 `site_status='closed'`。
- 實收：公益清單品項可登記實收（含 `claim_id` 綁定）。
- 眾籌：公益清單達標後，採購單的地址等於 `site_address`（§9）。

**救災回歸**：既有 `relief_*`、`org_*`、`concurrency` 測試全綠，`mutate.sh all` 全數 killed。

## 15. 鎖序

本案**不需要新的鎖**，也沒有新增或移除 `FOR UPDATE` / `FOR SHARE` / `ON CONFLICT`：
- 公益清單上線與恢復營運沿用 `organizations FOR SHARE → wishlists`（`wishlists.rs:1098-1101`、`:1084-1088`）。只是因為沒有事件，跳過 `relief_events FOR SHARE`（`org_sites.rs:32-38`）。救災據點的路徑不變。
- 建立公益清單不鎖事件；INSERT 前持有的鎖和現在一樣，上限仍是軟性的（`org_sites.rs:149-150`）。
- 撤銷 `organizations FOR UPDATE → wishlists`、restore `organizations → relief_events → wishlists FOR UPDATE OF w` 都不變。restore 只改判定的 CASE，所以加 mutant `org-restore-general-list`（§5.2）。
- 送審與通過的放寬只是拿掉交易內的檢查，不改鎖。

## 16. 已解決：組織清單依賴建立者個人帳號

草案原本列為「需要確認」。PR #253、#254 已修完（main 6039763），而且都以 `org_id` 判斷，方案 B 下對公益清單自動成立：
- 建立者停權時，分享頁、公開 SSE、支持目標照常（`public.rs:304`、`dashboard.rs:307`、`support.rs:13`）。
- 捐助者個人頁與好友動態改帶組織（`profiles.rs`、`friends.rs`）。
- 據點的檢舉不計入建立者的處分紀錄（`reports.rs:473`）；檢舉保留期不因建立者刪帳而縮短（`ratelimit.rs:155`）。
- 停權時補位 owner；`item.reopened`、`wishlist.closing` 改寄全體有效管理者；停權 purge 排除組織清單（`admin.rs`、`claims.rs`、`wishlists.rs:1153-1158`、`notify.rs`）。

仍保留的設計：認捐與贊助會對 `owner_id` 的使用者列取 `FOR SHARE`（`claims.rs:299-307`、`contributions.rs:214-221`），只擋已刪除的帳號；帳號刪除時會移交 `owner_id`（`account.rs:351-357`）。這對公益清單與據點相同，不在本案範圍。

## 17. 未確認事項

- **前端只讀了程式**：`s/[slug].vue` 不用改、`edit.vue` 其餘分支適用，是讀程式的推論，第二期要以 e2e 確認。
- **`paused_reason` 與 restore 對 NULL 的行為**：由讀 SQL 確定，沒有在現行程式上實測（查證時的實測是在草案 A 的 CHECK 下做的）。
- **mutant 錨點**：沒有逐一驗證 §5.2 列出的既有錨點，在實作的改寫後是否仍唯一。以 `mutate.sh all` 為準。
- **內容下架**（`reports.rs` 的 moderate，purge 在 `:632`）只清分享頁，組織頁靠 `s-maxage=10` 過期。沒有逐行讀 moderate 的 SQL；它不分型別，推定公益清單與據點相同。
- **事件建立加許可檢查**（§7.1 末項）會影響「許可全部被撤銷、但仍 verified」的既有組織。沒查線上是否有這類組織（production `ORGS_ENABLED` 關閉，推定沒有）。
- **後台統計**（`admin.rs:943`）與後台清單列表會把公益清單算成 relief。是否需要區分，沒有問過營運。

## 18. 留給實作者決定

- `org_sites::create` 內兩種模式的分支寫法，以及 `relief_publishable` 內許可檢查的條件寫法。前提是 §5.2 的錨點原文不變。
- 0085 的 `ADD CONSTRAINT` 要不要先 `NOT VALID` 再 `VALIDATE`（wishlists 表小，沒有差別）。
- 新文案的措辭、主控台類型標示的樣式（依 `assets/tokens.css`）。
- `sites/new.vue` 的模式切換用 query 還是路由。
