# 部署手冊（日常更新）

首次部署與完整檢查清單見 `deploy-backend-checklist.md`、`deploy-verification-2026-10-17.md`。本頁只寫「之後每次更新」的步驟。

**原則：永遠不在 VPS 編譯。** 後端映像只由 GitHub Actions 建置並推到 GHCR，VPS 上的 Dokploy 只拉映像並重新部署。

| 部分 | 位置 | 怎麼更新 |
|---|---|---|
| 前端 | Cloudflare Pages（`wishly-web`，`https://wishly.tw`） | 本機執行 `npm run deploy`（§2） |
| 後端 | Linode 東京 VPS，Dokploy 管理，經 Cloudflare Tunnel（`https://api.wishly.tw`） | CI 推映像 → VPS 每分鐘偵測 `latest` 變動並自動部署（§1） |
| 資料庫 | 同一台 VPS，Dokploy 的 `db` 服務 | 隨後端啟動自動套用 `db/migrations`（§3） |

## 1. 後端

**自動部署（2026-11 起）**：合併到 main → CI 全綠 → `publish-image` 推 `:<sha>` 並移動 `:latest` → VPS 上的 `wishly-autodeploy.timer` 每分鐘查 GHCR，`latest` 的 digest 一變就呼叫本機 Dokploy `POST /api/application.deploy`，之後每分鐘查 `deployment.all`，該次部署狀態為 `done`、且有健康的容器正在跑該 digest 才記為已部署（映像內建 HEALTHCHECK，新容器不健康時 Swarm 保留舊容器並 rollback，此時不記錄，滿 10 分鐘後重觸發）；`error` 或請求後 Dokploy 一直沒有紀錄時，距上次觸發滿 10 分鐘才重觸發。GitHub 不持有任何 VPS 或 Dokploy 憑證，Dokploy 也維持不對外。所以平常只需做下面的第 1、5、6 步確認；第 2–4 步是自動部署失效或暫停時的手動做法。

- **更新腳本**：改過 `wishly-autodeploy.sh` 後要在 VPS 重新安裝（`install -m 755 wishly-autodeploy.sh /usr/local/sbin/`）；新版要求在跑的映像已有 HEALTHCHECK，所以先部署映像、再安裝腳本。
- **看紀錄**：`journalctl -u wishly-autodeploy -n 50`（每次部署印出新舊 digest）；`systemctl list-timers wishly-autodeploy.timer`。
- **暫停**（例如資料庫維護）：`systemctl stop wishly-autodeploy.timer`；恢復：`systemctl start wishly-autodeploy.timer`（恢復後若 `latest` 已變會立即部署）。
- **回滾**：先暫停 timer，再在 Dokploy 把映像改成 `ghcr.io/erictheng93/wishly-api:<舊 SHA>` 並 Deploy；修好後把映像改回 `:latest` 再恢復 timer。暫停期間 Dokploy 釘在舊 SHA 時，timer 觸發的部署也只會重部署那個 SHA。
- **安裝 / 換憑證**：建立 `/etc/wishly-autodeploy.env`（root 600）：
  ```sh
  GHCR_USER=erictheng93
  GHCR_TOKEN=ghp_…            # 只需 read:packages；可沿用 Dokploy 拉映像的 PAT，到期日同樣記在 docs/TODO.md
  DOKPLOY_API_KEY=…           # Dokploy Profile → API/CLI 產生，設到期日，專給這支腳本用（可單獨撤銷）
  DOKPLOY_APP_ID=…            # GET /api/project.all 找 api（wishly-api-qyob9a）的 applicationId
  ```
  然後把 `scripts/vps/wishly-autodeploy.sh` 與 `autodeploy-install.sh` 複製到 VPS 同一目錄，以 root 執行 `bash autodeploy-install.sh`。第一次執行只記錄目前的 `latest`、不部署；憑證錯誤會在這一步就失敗。PAT 或 API 金鑰過期時 `journalctl` 會出現 401/403，部署停在舊版但執行中的容器不受影響。

1. **推到 main，等 CI。** `git push` 後，到 `https://github.com/erictheng93/wishly/actions` 看最新一次 `ci`。
   - `publish-image` 必須是綠色（它需要 `api`、`image`、`web`、`e2e` 全綠）。
2. **（手動時）確認映像版本。** 到 `https://github.com/erictheng93?tab=packages` → `wishly-api`，確認 `latest` 旁的 commit SHA 就是你要部署的 commit（與 `git log` 對照）。只改文件或只改前端的 commit 不會發佈映像，所以 `latest` 對應的是最近一個動到 API 的 commit。映像是 Private，需登入 GitHub。
3. **開隧道進 Dokploy。** 管理介面不對外：
   ```sh
   ssh -L 3001:localhost:3000 <VPS>
   ```
   瀏覽器開 `http://localhost:3001`。
4. **重新部署 `api`。** 專案 `wishly` → 環境 `production` → Application `api`（App Name `wishly-api-qyob9a`）→ Deploy / Redeploy，讓它重新拉 `ghcr.io/erictheng93/wishly-api:latest`。
   - **不要刪除重建 `db` 服務**：DB 容器名會改變，`DATABASE_URL` 失效。
   - replicas 維持 1。
   - **General → Provider 必須是 Docker**（`ghcr.io/erictheng93/wishly-api:latest`，憑證填在該分頁）。若是 Git / Github，Dokploy 會在 VPS 上編譯（2026-10-21 曾被改成 Git）。Docker 模式下 Redeploy 只拉映像，幾秒就完成。
   - 不要在 VPS 上 `git pull` 或編譯。
5. **看 Dokploy 日誌**，確認啟動、migration 沒有錯誤。
6. **驗證：**
   ```sh
   curl -s -o /dev/null -w "%{http_code}\n" https://api.wishly.tw/healthz   # 200
   curl -s -o /dev/null -w "%{http_code}\n" https://api.wishly.tw/readyz    # 403（對外由 WAF 封鎖，正常）
   gh workflow run uptime && sleep 5 && gh run watch "$(gh run list -w uptime -L 1 --json databaseId -q '.[0].databaseId')"   # 帶金鑰探測，應成功
   ```
   再手動走一次捐助流程。

**換版注意**
- 程式不處理 SIGTERM，換版時進行中的請求會被切斷；捐助有 `Idempotency-Key`，客戶端重試可恢復。
- Dokploy 是否「先起新容器再停舊容器」尚未實測，換版瞬間可能有兩個實例並存。
- 拉映像用的 GitHub PAT 有到期日，過期會 401（影響重新部署，不影響執行中的容器）。到期日記錄在 `docs/TODO.md`。
- Dokploy 的 Application → Docker Provider 分頁有自己的 Registry 憑證欄位，Settings 裡的 Registry 沒有被使用。
- Dokploy 環境變數編輯器可能未遮蔽機密值：不要用瀏覽器自動化或代理程式操作，也不要截圖貼出。

## 2. 前端

在 `apps/web` 執行（Turnstile Site key 是公開值，Secret key 不是）：

```sh
cd apps/web
NUXT_PUBLIC_TURNSTILE_SITE_KEY=0x4AAAAAAFYJ9opHhXnE6Dt_ npm run deploy
```

- 缺少該變數時 `scripts/check-prod-env.mjs` 會中止，這是刻意的。
- 建置時 `NUXT_DEMO` 為空，所以正式站沒有 `/s/demo` 等示範頁（回 404）。
- 輸出裡 `node:process` 的 `sideEffects` 警告無害，可忽略（Nitro 入口檔與 wrangler 的 unenv-preset 對不上）。若出現 `process is not defined` 或 `Buffer is not defined` 之類執行期錯誤才需處理。
- 驗證：`curl -s -o /dev/null -w "%{http_code}\n" https://wishly.tw/` 為 200，並開頁面看一次。

## 3. 有 migration 的版本

- Migration 只向前相容（expand → migrate → contract）：**同一版不要移除舊欄位**。回滾後端時，資料庫已套用的 migration 必須與舊版程式相容。
- **已套用的 migration 檔案內容不可修改**（連註解也不行），sqlx 會因 checksum 不符拒絕啟動。要改請新增 migration。
- 高風險 migration 前先手動執行一次 `/opt/wishly-backup/db-backup.sh`（§6），確認輸出 `ok` 再部署。

## 4. 回滾

- **後端**：Dokploy 保留前一個部署版本，可一鍵切回。確認新 migration 與舊版相容後才回滾。只有含 `set_ignore_missing`（本次修正）之後建置的映像，才能在較新的資料庫上啟動，更舊的映像會以 `VersionMissing` 中止；且 schema 必須保持向下相容。
- **前端**：Cloudflare Pages 部署紀錄切回前一版。
- **資料**：只能靠備份，見 §6。

## 5. 更新前後速查

- [ ] CI `publish-image` 綠色，`latest` SHA 正確
- [ ] 有 migration？向前相容、舊檔未改
- [ ] Dokploy `api` 的 Provider 是 Docker，部署後映像有 GHCR 的 RepoDigest（`docker image inspect`）
- [ ] Dokploy 只重新部署 `api`
- [ ] `/healthz` 200；`/readyz` 對外 403、`uptime` workflow 成功
- [ ] 前端首頁 200，手動走一次捐助流程

## 6. 資料庫備份與還原

兩套並行（2026-10-27 起）：**方案 A WAL-G**（WAL 持續歸檔＋每日基底備份，`archive_timeout=300`，**RPO ≤ 5 分鐘、PITR 7 天**）為主；**方案 B 每小時 `pg_dump`** 為獨立備援（有 Bucket Lock，VPS 被入侵也刪不掉）。腳本在 repo 的 `scripts/db-*`，VPS 上放在 `/opt/wishly-backup/`（改了腳本要用 `scp` 同步，不在 VPS 上 `git pull`）。

| 項目 | 位置 |
|---|---|
| 排程 | `/etc/cron.d/wishly-backup`，每小時第 17 分；日誌 `journalctl -t wishly-backup` |
| 本機副本 | `/var/backups/wishly/wishly-<UTC 時間>.dump`（0600，保留最近 48 份 ≈ 2 天） |
| 異地副本 | R2 `wishly-db-backups/postgres/`；憑證在 `/etc/wishly-backup/r2.env`（0600，範本 `scripts/db-backup.r2.env.example`）。檔案不存在時只做本機備份。`postgres/` 有 Bucket Lock 30 天（不可刪、不可覆寫），第 31 天由生命週期刪除 |
| 格式 | `pg_dump -Fc -Z zstd`：先壓縮再落地、上傳；`pg_restore` 直接讀 |
| WAL-G | 執行檔與設定在 `/opt/wishly-backup/walg/`，由 `scripts/walg-setup.sh` 安裝（`walg.env` 0400、owner 999，由 `r2.env` 轉出），以 `/walg:ro` 掛進 `db`；歸檔設定用 `ALTER SYSTEM` 寫在資料目錄（`archive_mode=on`、`archive_command='/walg/archive.sh wal-push %p'`）。R2 前綴 `wishly-db-backups/wal-g/`，zstd 壓縮，**沒有 Bucket Lock**（WAL-G 要能自行清理） |
| 基底備份 | `/etc/cron.d/wishly-walg`，每日 03:47 UTC 執行 `walg-basebackup.sh`，保留 8 份，舊 WAL 一併刪除；日誌 `journalctl -t wishly-walg` |
| 監看 | `db-backup.sh` 每小時檢查：`pg_stat_archiver` 最近一次失敗晚於成功，或最新基底備份超過 26 小時（`BASE_MAX_AGE_HOURS`），就以錯誤結束、不 ping，由 healthchecks.io 告警 |

⚠ **`db` 的 compose 必須含 `- /opt/wishly-backup/walg:/walg:ro`**（Dokploy 後台與 VPS 上的檔案都要有）。少了這行，容器重建後歸檔會一直失敗，WAL 堆積直到磁碟滿。

**還原演練**（每季一次，兩種都做，記錄在 `docs/TODO.md` 已完成區）：

PITR（方案 A）：`/opt/wishly-backup/walg-restore-drill.sh ['2026-10-27 09:00:00+00']`，從 R2 取最新基底備份、重播 WAL 到指定時間（省略則重播到最後），在暫存容器內升格後對帳；腳本會在暫存實例關掉 `archive_mode`，避免把新時間線推進正式歸檔。

邏輯備份（方案 B）：

```sh
ssh root@<VPS>
/opt/wishly-backup/db-restore-drill.sh "$(ls -1t /var/backups/wishly/*.dump | head -1)"
# 從 R2 演練：先 docker run --rm --env-file /etc/wishly-backup/r2.env -v /tmp:/data rclone/rclone:1.68.2 copy --bind 0.0.0.0 r2:wishly-db-backups/postgres/<檔名> /data/
```

腳本會在無網路的暫存容器還原，然後跑 `db-reconcile.sql`（與測試的 `assert_all_reconciled` 同條件）。最後一行 `還原演練通過…耗時 N 秒` 就是資料庫部分的 RTO，對帳失敗會以非 0 結束。

**真正還原到正式**（資料毀損、誤刪）：
1. Dokploy 停掉 `api`，避免繼續寫入。
2. 先備份現況：`/opt/wishly-backup/db-backup.sh`（留作事後分析）。
3. 在既有 `db` 容器內重建資料庫（**不要刪除重建 `db` 服務**，否則容器名改變）。postgis 映像在預設庫預裝了擴充，所以要從 `template0` 建，否則 `pg_restore` 會撞到 `schema "tiger" already exists`：
   ```sh
   D=wishly-db-2y7t3r-db-1
   docker exec $D psql -U wishly -d postgres -c "DROP DATABASE wishly WITH (FORCE)"
   docker exec $D createdb -U wishly -T template0 wishly
   docker exec -i $D pg_restore -U wishly -d wishly --no-owner --exit-on-error < /var/backups/wishly/<檔名>.dump
   docker exec -i $D psql -U wishly -d wishly -X < /opt/wishly-backup/db-reconcile.sql
   ```
4. 啟動 `api`，執行 §1 的驗證。

## 7. 外部監控（/readyz）

主要監控是 Cloudflare Worker `wishly-uptime`（`apps/uptime`，Cron 每 5 分鐘）：帶 `X-Monitor-Key` 打 `https://api.wishly.tw/readyz`，連續 3 次失敗寄一封告警信，恢復時再寄一封（寄件人 `uptime@wishly.tw`）。`/readyz` 會查 DB，所以對外用 WAF 封鎖，只放行帶金鑰的請求。Dokploy 的內部探針直連容器、不經 Cloudflare，不受影響。`.github/workflows/uptime.yml` 僅作備援。

**一次性設定（依序做；金鑰不要貼給任何人或代理程式）：**

1. 在自己的終端機產生金鑰，同時存進 GitHub secret 並複製到剪貼簿（不會印在螢幕上），再貼進密碼管理器：
   ```sh
   openssl rand -hex 32 | tr -d '\n' | tee >(pbcopy) | gh secret set MONITOR_KEY -R erictheng93/wishly
   ```
   已經設過但手邊沒有原金鑰（GitHub secret 無法讀回）時，同樣用這行產生新金鑰，並同時更新三處：GitHub secret（這行已完成）、步驟 2 的 WAF 規則、步驟 4 的 Worker secret。三處改完之前的探測會回 403。
2. Cloudflare → wishly.tw → Security → WAF → Custom rules → Create rule（已存在就 Edit），名稱 `block-public-readyz`，Edit expression 貼上（把 `<KEY>` 換成金鑰），Action 選 **Block**：
   ```
   (http.host eq "api.wishly.tw" and http.request.uri.path eq "/readyz" and not any(http.request.headers["x-monitor-key"][*] eq "<KEY>"))
   ```
3. 驗證：
   ```sh
   curl -s -o /dev/null -w "%{http_code}\n" https://api.wishly.tw/readyz   # 403
   gh workflow run uptime   # 到 Actions 頁確認成功
   ```
4. 部署 Worker 並設兩個 secret（wrangler 用 `apps/web` 裝好的那份，先在 `apps/web` 跑過 `npm install`；未登入先 `wrangler login`）。首次部署會自動建立 KV；若 wrangler 把 KV id 寫回 `wrangler.jsonc`，一併提交。兩個 secret 照下面順序設：
   ```sh
   cd apps/uptime
   ../web/node_modules/.bin/wrangler deploy
   ../web/node_modules/.bin/wrangler secret put MONITOR_KEY   # 貼上金鑰
   ../web/node_modules/.bin/wrangler secret put ALERT_TO      # 收件信箱（Email Routing 已驗證的目的地）；本 repo 公開，不可寫進檔案
   ```
5. 備援 workflow 的通知：GitHub → Settings → Notifications → Actions：勾選 Email、「Only notify for failed workflows」。排程失敗的信寄給**最後修改排程的人**。

**驗證 Worker：**

1. 看排程執行（在 `apps/uptime`）：`../web/node_modules/.bin/wrangler tail`，等下一個 5 分鐘整點，應看到一次成功的 scheduled 事件，沒有 `attempt` 警告。
2. 測試告警：先確認原金鑰在密碼管理器，再把 Worker 的金鑰改錯：`echo wrong | ../web/node_modules/.bin/wrangler secret put MONITOR_KEY`。約 6 分鐘內收到 HTTP 403 告警信（新部署的 Cron 最久可能要 15 分鐘生效）。
3. 還原：`../web/node_modules/.bin/wrangler secret put MONITOR_KEY` 貼回原金鑰，下一輪收到恢復信。

**收到告警時：**看信裡（或備援 workflow 失敗那次）的狀態碼。403 = 金鑰與 WAF 規則不一致（換金鑰時三處要一起改）；503 = DB 連不到；0（workflow 顯示 000）/ 52x = 伺服器或 Tunnel 掛了。

**限制：**Worker 跑在 Cloudflare，Cloudflare 本身全面故障時不會告警。備援的 GitHub 排程實測間隔中位數約 7 小時（最長 26 小時），且 repo 60 天沒有任何活動會自動停用。

## 8. 整機恢復（VPS 掛掉或遺失）

目標 RTO ≤ 1 小時（PRD），**尚未實際計時**，見 `docs/TODO.md` P0。VPS 上只有以下東西不在 repo 裡，恢復時要從別處取回：

| 東西 | 來源 |
|---|---|
| 資料庫 | R2 `wishly-db-backups`：`wal-g/`（PITR，優先）或 `postgres/`（每小時 dump） |
| `api` 環境變數（含 `SHIPPING_ENC_KEY`）、`db` 的 `POSTGRES_PASSWORD`、GHCR PAT | 密碼管理器 |
| `/etc/wishly-backup/r2.env` | 密碼管理器（備份 token 的 Access Key ID／Secret） |
| Tunnel token | Cloudflare Zero Trust → Networks → Tunnels → 既有 tunnel → 重新取得 token |

步驟（每一步完成記下時間）：

1. **建新 VPS**：Linode 東京、Ubuntu 24.04，放入 SSH 公鑰。記下新 IPv4。
2. **先改 R2 token 的 IP 限制**：Cloudflare → R2 → Manage API Tokens → `wishly-db-backups-rw`，Client IP 改成新 IPv4。否則下載備份會得到 403。
3. **主機加固**：`scp scripts/vps/*.sh root@<新IP>:/root/` 後依序執行 `ssh-harden.sh`、`firewall-install.sh`（見 checklist §2.3）。
4. **安裝 Dokploy**：`curl -sSL https://dokploy.com/install.sh | sh`。原本是 v0.30.8，新版介面可能不同。之後只經 `ssh -L 3001:localhost:3000` 進入，先設管理員與 2FA。
5. **備份工具**：
   ```sh
   mkdir -p /opt/wishly-backup /etc/wishly-backup && chmod 700 /opt/wishly-backup /etc/wishly-backup
   # 從本機：scp scripts/db-*.sh scripts/db-reconcile.sql scripts/walg-*.sh root@<新IP>:/opt/wishly-backup/
   # 照 §6 的方式在 VPS 上輸入金鑰，寫 /etc/wishly-backup/r2.env（0600）
   /opt/wishly-backup/walg-setup.sh
   ```
6. **建 `db`（Dokploy Compose，Raw）**：專案 `wishly` → 環境 `production` → Compose `db`，內容與舊的相同（`postgis/postgis:16-3.4`、`pgdata` volume、`/opt/wishly-backup/walg:/walg:ro` 掛載、`dokploy-network`、`POSTGRES_PASSWORD` 取自密碼管理器）。**先 Deploy 一次讓 volume 建立，再 Stop**。記下新的 volume 名（`docker volume ls | grep pgdata`）與容器名。
7. **把資料還原進 volume**（PITR 到最後；要回到特定時間點就加 `recovery_target_time`）：
   ```sh
   V=<新的 pgdata volume>
   docker run --rm --user 999 -v $V:/var/lib/postgresql/data -v /opt/wishly-backup/walg:/walg:ro \
     --entrypoint sh postgis/postgis:16-3.4 -c '
   set -e; D=/var/lib/postgresql/data
   find "$D" -mindepth 1 -delete
   /walg/archive.sh backup-fetch "$D" LATEST
   chmod 700 "$D"; touch "$D/recovery.signal"
   echo "restore_command = '"'"'/walg/archive.sh wal-fetch %f %p'"'"'" >> "$D/postgresql.auto.conf"'
   ```
   在 Dokploy Start `db`。重播完會自動升格，之後在新時間線上繼續歸檔到同一個前綴（舊時間線的 WAL 不會被覆寫）。確認方式：
   ```sh
   D=<新的 db 容器名>
   docker exec $D psql -U wishly -d wishly -Atc "select pg_is_in_recovery()"   # f
   docker exec -i $D psql -U wishly -d wishly -X < /opt/wishly-backup/db-reconcile.sql
   ```
   WAL-G 失敗時改用 §6「真正還原到正式」的 pg_dump 流程，從 R2 `postgres/` 下載最新的 dump。
8. **建 `api`**：Application，Provider **Docker**，`ghcr.io/erictheng93/wishly-api:latest`，在該分頁填 GHCR 憑證；環境變數照 `deploy-verification-2026-10-17.md` §4.2，值取自密碼管理器。**`DATABASE_URL` 的主機改成新的 db 容器名**。replicas 1，不發布埠。
9. **建 `cloudflared`**（Compose，內容同舊的，填 Tunnel token）。到 Tunnel 的 Routes 把 `api.wishly.tw` 的 Service URL 改成 **新的 api App Name**：`http://<新 App Name>:8080`。
10. **排程**：
    ```sh
    echo "17 * * * * root /opt/wishly-backup/db-backup.sh 2>&1 | logger -t wishly-backup" > /etc/cron.d/wishly-backup
    echo "47 3 * * * root /opt/wishly-backup/walg-basebackup.sh 2>&1 | logger -t wishly-walg" > /etc/cron.d/wishly-walg
    /opt/wishly-backup/walg-basebackup.sh && /opt/wishly-backup/db-backup.sh   # 新時間線的第一份基底備份
    ```
11. **驗證**：§1 的 `/healthz`、`/readyz`；`scripts/vps/verify-tunnel-only.sh`；手動走一次捐助；Dokploy 的 `db` compose 內容與磁碟上的檔案一致（§6 的 ⚠）。
12. **收尾**：更新文件中的 VPS IP（本手冊、`deploy-verification`、本機 `~/.ssh/config`）；Linode 舊機若還在，確認刪除前已無需要的資料。

## 9. 地圖圖磚：切換、更新、還原

事件頁 `/e/{slug}` 的據點地圖與設定圖釘的地圖，**國土測繪中心失效時會在瀏覽器自動改用 R2，不需重新部署**；兩邊都失敗才隱藏地圖，據點列表與認捐不受影響。判定條件見 `docs/superpowers/specs/2026-12-29-relief-event-map-design.md`「自動切換」。

建置時變數 `NUXT_PUBLIC_MAP_TILES` 決定先用哪個來源：

| 值 | 先用的來源 |
|---|---|
| `nlsc`（預設） | 內政部國土測繪中心 WMTS。免申請，沒有公開的流量上限或可用性保證。官方 FAQ 不允許把一般圖層大量快取後再提供服務，**不可用我們的 CDN 代理**。失效時自動改用下一列 |
| `pmtiles` | R2 `wishly-media` 的 `maps/`：`https://media.wishly.tw/maps/taiwan-20261228.pmtiles`。跳過國土測繪中心，失敗時不會退回 |

### 9.1 何時手動改成 `pmtiles`

平常不用動。只有國土測繪中心**長時間**故障時才值得改：對方不回應時，每個分頁第一次開地圖要先等約 8 秒才會自動切換，直接指定 R2 可省去等待。恢復後切回 `nlsc`。

在 `apps/web` 執行（必帶變數同 §2）：

```sh
# 切到 pmtiles
NUXT_PUBLIC_MAP_TILES=pmtiles NUXT_PUBLIC_TURNSTILE_SITE_KEY=0x4AAAAAAFYJ9opHhXnE6Dt_ npm run deploy
# 切回 nlsc
NUXT_PUBLIC_MAP_TILES=nlsc NUXT_PUBLIC_TURNSTILE_SITE_KEY=0x4AAAAAAFYJ9opHhXnE6Dt_ npm run deploy
```

部署後開一個有座標據點的事件頁，確認地圖、標記與來源標示。切到 `pmtiles` 期間，之後每次前端部署都要帶 `NUXT_PUBLIC_MAP_TILES=pmtiles`，否則會回到 `nlsc`。

### 9.2 演練（開放 `ORGS_ENABLED` 前必做）

預覽站需要一個可連到的後端（`ORGS_ENABLED` 開啟、有事件與帶座標的上線據點；做法見 README「臨時公開測試」）。

1. 部署到預覽站：
   ```sh
   NUXT_PUBLIC_MAP_TILES=nlsc NUXT_API_PROXY=https://<後端網址> npm run deploy:preview
   ```
2. 開事件頁，右下角來源標示應為內政部國土測繪中心，且沒有 `media.wishly.tw/maps/` 的請求。
3. **驗證自動切換**：在開發者工具封鎖 `wmts.nlsc.gov.tw`（Chrome：Network → 對任一圖磚按右鍵 → Block request domain），重新整理，數秒內應自動改用 R2。檢查：地圖出現；切換繁中、簡中、英、越、印尼五語，地名跟著介面語言；標記可點、小卡可前往據點；開發者工具的 `.pmtiles` 請求回 206；右下角來源標示為 OpenStreetMap、Protomaps。看完解除封鎖。
4. **驗證直接用 R2**：再部署一次並開事件頁，來源標示一開始就是 OpenStreetMap，且沒有 `wmts.nlsc.gov.tw` 的請求：
   ```sh
   NUXT_PUBLIC_MAP_TILES=pmtiles NUXT_API_PROXY=https://<後端網址> npm run deploy:preview
   ```
5. 記錄第 3 步從重新整理到 R2 地圖出現的時間。

### 9.3 更新圖磚

檔名帶日期、快取為 immutable：一律上傳新檔再改檔名，不覆蓋舊檔。

**R2 的檔案隨時可能被用到**，即使線上設定是 `nlsc`：不可先刪舊檔再部署，否則國土測繪中心一失效，地圖就會消失。`maps/fonts/`、`maps/sprites/` 也一樣。

1. 確認登入帳號：`npx wrangler whoami`（在 `apps/web`）。
2. 在新的空目錄寫下裁切範圍 `region.geojson`（本島與澎湖、金門、馬祖）：
   ```json
   {
     "type": "Feature",
     "properties": {},
     "geometry": {
       "type": "MultiPolygon",
       "coordinates": [
         [[[119.2, 21.8], [122.2, 21.8], [122.2, 25.4], [119.2, 25.4], [119.2, 21.8]]],
         [[[118.13, 24.36], [118.52, 24.36], [118.52, 24.56], [118.13, 24.56], [118.13, 24.36]]],
         [[[119.85, 25.9], [120.55, 25.9], [120.55, 26.42], [119.85, 26.42], [119.85, 25.9]]]
       ]
     }
   }
   ```
3. 在同一目錄裁切（`<YYYYMMDD>` 是 Protomaps 的每日建置日期）：
   ```sh
   docker run --rm -v "$PWD":/data protomaps/go-pmtiles extract \
     https://build.protomaps.com/<YYYYMMDD>.pmtiles /data/taiwan-<YYYYMMDD>.pmtiles \
     --region=/data/region.geojson --maxzoom=15
   ```
4. 檔案須小於 300 MiB（wrangler 單檔上限），然後上傳：
   ```sh
   npx wrangler r2 object put wishly-media/maps/taiwan-<YYYYMMDD>.pmtiles --remote \
     --file <輸出檔的絕對路徑> --cache-control "public, max-age=31536000, immutable"
   ```
5. 把 `apps/web/app/utils/mapStyle.ts` 的 `PMTILES_FILE` 改成新檔名後部署（先照 §9.2 在預覽站看過）。
6. 舊檔保留到新版部署並確認正常，且已開著舊版頁面的使用者大致離開（至少隔天）再刪。**還原**：把 `PMTILES_FILE` 改回舊檔名重新部署。

字型與圖示在 `maps/fonts/`、`maps/sprites/`（取自 `protomaps/basemaps-assets`）。

### 9.4 R2 CORS

`wrangler r2 bucket cors set` 是**整份取代**，必須同時保留圖片上傳的 `PUT` 規則。先用 `npx wrangler r2 bucket cors list wishly-media` 存下現有設定，再寫 `cors.json`：

```json
{
  "rules": [
    {
      "allowed": { "origins": ["https://wishly.tw"], "methods": ["PUT"], "headers": ["Content-Type"] },
      "maxAgeSeconds": 3600
    },
    {
      "allowed": { "origins": ["*"], "methods": ["GET", "HEAD"], "headers": ["Range", "If-Match"] },
      "exposeHeaders": ["ETag", "Content-Range", "Content-Length"]
    }
  ]
}
```

```sh
npx wrangler r2 bucket cors set wishly-media --file cors.json
# 驗證：Range 回 206 且帶 access-control-allow-origin
curl -s -D - -o /dev/null -H 'Origin: https://wishly.tw' -H 'Range: bytes=0-99' \
  https://media.wishly.tw/maps/taiwan-20261228.pmtiles
```

改完另外在網站實際上傳一張圖片，確認 `PUT` 仍可用。

### 9.5 部署順序（據點座標首次上線）

**後端先上線並驗證，再部署前端。** 前端先上線時，舊後端會有兩種結果：

- 建立據點時帶座標：整筆回 422（`NewSite` 有 `deny_unknown_fields`），據點建不起來。
- 編輯頁按「儲存位置」：舊後端忽略不認得的 `location`，畫面顯示已儲存，實際沒有存。

這次沒有新路由，不能用 401 / 404 判斷後端版本，改用下列方式確認：

- **組織功能已開啟**：找一個有上線據點的事件，看 `sites[]` 有沒有 `location` 鍵（值可以是 `null`）：
  ```sh
  curl -s https://api.wishly.tw/api/v1/public/relief-events/<slug> | jq '.sites[0] | has("location")'   # true
  ```
- **組織功能關閉**（`ORGS_ENABLED` 未開）：該端點一律回 404，看不出版本。改照 §1 第 2 步與 §5，確認 `latest` 的 commit SHA 已包含據點座標的 commit，且 Dokploy 執行中的映像就是它，`/healthz` 回 200。

回滾時順序相反：先切回前端，再回滾後端。
