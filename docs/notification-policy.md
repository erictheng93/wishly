# 通知政策

站內通知是主要管道，Email 是補充。這份文件是通知行為的唯一來源：新增或調整通知時，改 `apps/api/src/notify.rs` 的 `category`、`email_tier`，並同步更新這裡。

## 站內通知

- 所有會員通知都會進站內，只有兩種情況例外：驚喜鎖定中的受贈者端通知，以及使用者關閉了該類站內通知。
- 站內通知不受安靜時段、Email 延後或 Email 開關影響，寫入後立即提示前端，不需重新整理。
- 帳務、安全與期限類不可關閉。送禮進度、社交與生日可分別關閉站內或 Email（`inbox_gifts`、`email_gifts`、`inbox_social`、`email_social`，缺鍵視為開啟）。
- `wishlist.supported`（有人把你的清單設為支持對象）屬社交類、只留站內，只發給個人清單擁有者或組織的 owner / coordinator。
- 組織通知（`org.review`、`org.permit_*`、`org.event_hidden`、`org.event_restored`）發給組織的 owner 與 coordinator（未停用、帳號未刪除），volunteer 不收；`org.invite` 只寄受邀者。`org.event_restored` 在事件取消下架、因下架而暫停的據點自動恢復營運時發，payload 帶恢復數。

## Email 判斷標準

一封信至少要符合下列一項才值得寄：

1. 錯過會有實際損失：錢、期限、實體物資或法規責任。
2. 需要站外留存證明：安全事件或金額變動。
3. 收件人沒有別的管道：進不了帳號，或沒有帳號。
4. 值得把人帶回來，而且頻率低。

## Email 四級

### 第一級：立刻寄，不可關閉（`Immediate`）

| 類別 | kind |
|---|---|
| 驗證碼 | 登入、註冊、重設密碼（直接寄送，不進站內） |
| 安全 | `auth.password_changed`、`auth.new_device`（驗證碼登入只進站內）、`auth.mfa_enabled`、`auth.mfa_reset`、`auth.recovery_regenerated`、`auth.identity_linked`、`auth.identity_unlinked` |
| 帳號處分 | `account.suspended`、`account.restored` |
| 金流 | `topup.credited`、`cash_refund.updated`、`wallet.frozen`、`wallet.unfrozen`、`wallet.chargeback`、`order.failed`、`order.partial_refund`、`funding.expired`、`funding.released`、`item.removed` |
| 組織與治理 | `org.invite`、`org.review`、`org.permit_reviewed`、`org.permit_rejected`、`org.permit_revoked`、`org.permit_expiring`、`org.permit_expired`、`org.event_hidden`、`org.event_restored`、`wishlist.moderated` |
| 緊急期限 | `site.paused`（payload `general` 為真＝公益清單，無事件的組織清單，文案用「清單」而非「據點」；kind、分級、連結不變）、`wishlist.closing` |
| 營運 | `staff.digest`（依營運角色只列負責件數：moderator 檢舉 / 組織 / 許可、finance 現金退款 / 訂單、寄送失敗只給 admin，admin 全部；support 不寄）；待審組織另附「逾期」件數（`orgs_overdue`，簡化定義＝等待超過 5 個日曆天；後台組織列表的逾期是超過 3 個工作日，兩者刻意不同，SQL 內不算工作日；另附「無有效管理者的組織」件數 `orgs_unmanaged`＝verified 且沒有未停用、未停權的 owner / coordinator，>0 才列，只給營運參考，不自動關閉據點） |

### 第二級：不可關閉，09:00 才寄（`Daytime`）

`claim.purchase_reminder`、`claim.list_closed`、`claim.cancelled_by_owner`、`claim.item_removed`、`support.new`。

`claim.cancelled_by_owner` 的收件人是該筆認領的捐助者。管理者選填的取消原因只隨通知送出；稽核紀錄只記「有填原因」，不存原文。

`support.new`（有新的客服工單，#92）發給未停權、未刪除且有 `support` 或 `admin` 角色的營運，在建立工單或提出者補充訊息時寫入；歸類為帳號類（不可關閉），站內立即出現、連到 `/admin/support`，Email 白天才寄（工單不是安全事件，等到 09:00 不會有損失，但營運人員要知道有待辦）。防洪：某位營運已有一則未讀的 `support.new`（已進站內未讀，或仍在 outbox 尚未寫站內）就不再新增，讀過後下一張工單才再通知；併發送出時偶爾多一則。payload 為空，不含工單內文、Email 與提出者身分。

`claim.purchase_reminder` 每筆認領只寄一封，在截止前 24 小時（2026-11 起拿掉 3 天前那封，避免一週內連收兩封提醒）。期限早於下一個 09:00 時立刻寄。

### 第三級：預設開、可關閉，09:00 才寄（`Optional`）

| 對象 | kind |
|---|---|
| 捐助者 | `claim.expired`、`order.delivered`、`claim.thank_you`、`claim.receipt_received` |
| 擁有者 | `owner.delivered`、`owner.order_failed`、`event.summary` |
| 社交 | `friend.request`、`birthday.friend`、`birthday.nudge` |

#### 謝卡與物資實收回饋（#101）

- `claim.thank_you` 屬送禮類，會員依 Gifts 設定接收站內與 Email 通知。信件和推播只提示有新謝卡，從連結開啟該筆「我的送禮」閱讀全文。
- `claim.receipt_received` 同屬送禮類。志工登記實收時，只有附上捐助者提供的認領編號、品項與整筆數量吻合才通知該會員。備註限組織內部；作廢後尚未寄送的通知會取消，「我的送禮」以有效收據即時顯示實收狀態。
- 舊訪客可持原有訪客憑證在「我的送禮」閱讀謝卡與查詢實收，這兩種通知都不寄到舊訪客自行填寫的信箱。

### 第四級：會員不寄，只留站內（`InAppOnly`）

`claim.confirmation`、`friend.accepted`、`item.reopened`、`claim.cancelled_by_donor`、`topup.expired`、`wishlist.supported`、`report.resolved`、`support.replied`、`profile.date_soon`。

組織據點的 `item.reopened`、`wishlist.closing` 與其他清單管理者通知一致，寄給組織所有未停用、未停權、未刪除的 owner / coordinator（個人清單仍只給 owner_id）；`enqueue_owner` / `enqueue_org_owners` 同樣不寄給被停權的成員。

`report.resolved`（檢舉結案回饋）只發給登入的檢舉者，訪客與匿名檢舉者不通知；歸類為帳號類（不可關閉站內）、只留站內。payload 只有 `outcome`（`actioned` / `dismissed`），不含被檢舉對象、被檢舉者身分或 staff 備註；同一次批次結案（下架清單、停權使用者、撤銷組織）每位檢舉者只收一則。

`support.replied` 在客服新增訊息或回覆結案時發給會員工單的提出者。這是不可關閉的帳號類站內通知，連到 `/support`，payload 為空。訪客以工單編號和原聯絡 Email 主動索取一次性驗證信，驗證後在客服頁查看對話。驗證信只提供存取連結。未登入工單沒有任何系統通知，由營運依 `docs/ops-support-runbook.md` 從客服信箱寄信告知有新進度。營運端收到新工單或補充資料的提示見第二級 `support.new`。

`profile.date_soon`（好友的重要日子 7 天內到來，每個日子每年一次）屬社交類、只留站內；對象為作者的好友（可見性 close 時僅摯友），排除任一方向封鎖與已關閉站內社交通知者，private 不通知；寄前重驗可見性，改期 / 改對象會重新評估。

送禮進度 `claim.item_changed`、`crowdfund.funded`、`order.shipped`、`owner.funded`、`owner.shipped`（2026-11 起，`PushOnly`）：會員不寄 Email，但**仍會推播**，時機與合併同第三級。打開 App 就看得到，錯過也沒有損失；品項修改有時效，所以保留推播。送達與訂單失敗仍寄 Email。

舊訪客沒有站內通知，這些 kind 若寄給舊訪客仍照常寄信。

## Email 寄送規則

- **安靜時段：** 台北 21:00–09:00，第二、三級延後到 09:00，不算寄送嘗試。
- **品項修改：** 每次修改都立刻出現一則站內通知，會員不寄 Email（只推播）。推播與舊訪客的 Email 從修改起延後 10 分鐘，同一人同一品項的修改併成一封，內容以寄出當下為準；寄出後至少隔 1 小時才寄下一封。窗口內取消支持就不寄。
- **同類合併：** `claim.purchase_reminder`、`claim.expired` 等同收件人的同類通知併成一封。白天第一輪就合併時，站內也只有一則（標題附「共 N 件」，內文列出其餘品項）；安靜時段延後的通知已各自進站內，09:00 只合併 Email。`claim.item_changed` 的站內通知一律逐次保留（見上）。
- **重試：** 最多 6 次，退避 1m / 5m / 30m / 2h / 6h。營運可重新排入近 7 天的失敗通知。
- **退訂連結：** 只有第三級的會員信，以及寄給舊訪客的信才附。
- **不寄的情況：** 帳號沒有 Email 時只有站內通知。
- **語言：** 站內通知與 Email 用帳號的通知語言（`users.locale`，寄出當下讀取；zh-TW、zh-CN、en、vi、id，zh-CN 簡體由繁中文案執行期轉換）。開戶時取當時的介面語言，之後只能在設定頁「通知語言」修改；切換網頁介面語言或打開 `/en`、`/vi`、`/id` 前綴網址都不會改它。

寄信與站內寫入分開：一批通知先全部寫入站內，再以最多 5 個併發寄信，SMTP 卡住不影響站內。

## 寄信量統計

寄信量看兩個來源：`notifications`（通知信）與 `otp_challenges`（驗證碼信不進通知表，每列就是一封）。

`notifications` 裡 `status = 'sent'` 不等於寄了一封信，以下兩種要排除：

- `last_error` 以 `bundled:` 開頭：被併進另一封信。
- `last_error = 'push only'`：`PushOnly` 只推播。標成 `sent` 是為了讓品項修改的 1 小時冷卻能看 `sent_at`。

只留站內、Email 靜音、沒有 Email 地址都標 `cancelled`，不會被算到。

```sql
SELECT kind, count(*) AS mails, count(DISTINCT user_id) AS users
  FROM notifications
 WHERE status = 'sent' AND sent_at > now() - interval '30 days'
   AND COALESCE(last_error, '') NOT LIKE 'bundled:%'
   AND COALESCE(last_error, '') <> 'push only'
 GROUP BY kind
UNION ALL
SELECT 'otp.' || purpose, count(*), count(DISTINCT email)
  FROM otp_challenges WHERE created_at > now() - interval '30 days'
 GROUP BY purpose
ORDER BY mails DESC;
```

驗證碼列的 `users` 是不同 email 數。這只算送出去的信，退信等實際送達結果要看 Cloudflare Email 後台。

## 推播

Web Push 是 APP 外的提醒，開關在每台裝置上，需使用者主動開啟。

- **時機與合併：** 跟 Email 相同。安靜時段延到 09:00（第一級除外），品項修改 10 分鐘合併、同人同品項至少隔 1 小時。
- **第四級不推：** 使用者剛做完或不需要處理的事，留在站內即可。送禮進度（`PushOnly`）不寄 Email 但會推。
- **與 Email 無關：** 關閉 Email 或沒有 Email 地址，仍然會推播。關閉該類站內通知才會停止。
- **內容：** 只有標題與站內路徑，不放內文，避免在鎖定畫面外洩。
- **失敗：** 只記 log，不重試，也不影響通知狀態。

原生殼（Tauri）目前不支援系統推播，只有 App 開著時的站內通知。

## 內容底線

通知不得帶捐助者身分，也不新增「有新捐助」通知（D58）。驚喜鎖定中，受贈者端通知一律不寄、不進站內。

## 即時連線

| 項目 | 公開頁 SSE | 站內通知串流 |
|---|---|---|
| 驗證 | 匿名 | 登入 |
| 單位上限 | 每 IP 16 條 | 每位使用者 6 條 |
| 全站上限 | 2000 條 | 4000 條 |

兩邊名額各自獨立，互不排擠。站內串流按使用者計算，所以共用對外 IP 的行動網路（CGNAT）使用者不會互相影響。

- **背景分頁：** 隱藏 1 分鐘後斷線，回到前景重連並補抓一次。
- **避免同時湧入：** 重連延遲隨機放大最多 50%，連線存活 25–35 分鐘依使用者分散。
- **名額已滿（429 / 503）：** 前端立刻改為每 15 秒輪詢，連線恢復後停止。
- **斷線偵測：** 45 秒沒收到任何資料（伺服器每 15 秒心跳）就重連，涵蓋休眠或切換網路。
- **請求合併：** 一連串訊號只會觸發一次進行中的抓取，加上結束後一次補抓。

### 容量實測（2026-10-31）

本機單一 API 程序（debug build），未經 TLS 與 Cloudflare Tunnel：

| 指標 | 結果 |
|---|---|
| 2000 條連線 | 全部成功，約 1.1 秒建立 |
| 超過上限 | 4300 條中 4000 條成功，其餘 300 條回 503 |
| 記憶體 | 每條約 52 KB，4000 條時常駐約 150 MB |
| 訊號到達延遲 | p50 約 7 毫秒，p99 約 49 毫秒 |

### 上線後觀察

沒有 metrics 系統，API 每小時寫一筆 log：沒有被拒時是 info `sse connections`，有被拒時是 warn `sse connections rejected`，欄位為 `public`、`public_rejected`、`inbox`、`inbox_rejected`。

`inbox_rejected` 持續大於 0 時，先確認 VPS 記憶體與檔案描述元上限，再調高 `apps/api/src/inbox.rs` 的 `MAX_STREAMS_TOTAL`。
