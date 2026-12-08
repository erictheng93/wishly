# 後端映像。build context 必須是 repo 根目錄（migrations 以 sqlx::migrate! 編譯期內嵌，路徑 ../../db/migrations）：
#   docker build -f apps/api/Dockerfile -t wishly-api .
# 環境變數見 apps/api/.env.example；未設 APP_ENV 即 production（缺機密會拒絕啟動），容器內需設 BIND=0.0.0.0:8080。
FROM rust:1.100.1-bookworm AS build
WORKDIR /app/apps/api
# 依賴層：只複製 manifest，用空殼編譯一次，之後改 src 不必重編依賴。
COPY apps/api/Cargo.toml apps/api/Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && echo '' > src/lib.rs \
 && cargo build --release --locked --bin wishly-api \
 && rm -rf src
COPY db/migrations /app/db/migrations
COPY apps/api/src ./src
# COPY 保留 checkout 時的 mtime，比空殼編譯早；不 touch 的話 cargo 會判定不需重編，映像裡就是空殼。
# 不可改回刪 target 內的指紋檔：那是 cargo 內部路徑，1.100 換過位置（2026-12-08 因此出過空殼映像）。
RUN touch src/main.rs src/lib.rs && cargo build --release --locked --bin wishly-api
# 防線：空殼只有數百 KB、正式版數十 MB；沒編到真正的原始碼就讓建置失敗。
RUN test "$(stat -c%s target/release/wishly-api)" -gt 10000000

# distroless/cc：glibc 與 CA 憑證，無 shell、非 root。映像無 curl，由執行檔自己探 /healthz；
# 有 HEALTHCHECK，Swarm 的 start-first 更新要等新容器健康才換手、否則 rollback；/healthz 不碰 DB，DB 短暫故障不會重啟容器。
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app/apps/api/target/release/wishly-api /wishly-api
ENV RUST_LOG=info
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=3s --start-period=120s --retries=3 CMD ["/wishly-api", "healthcheck"]
ENTRYPOINT ["/wishly-api"]
