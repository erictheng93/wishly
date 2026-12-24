// Cron Worker：每 5 分鐘探測 /readyz，故障與恢復各寄一封信。
// secrets：MONITOR_KEY（與 WAF 規則一致）、ALERT_TO（收件人；本 repo 公開，信箱不可寫進檔案）。
// shortcut: 監控跑在 Cloudflare 上，Cloudflare 本身全面故障時不會告警；需要涵蓋時另加非 Cloudflare 的外部探測。
const URL_READYZ = 'https://api.wishly.tw/readyz';
const FLAG = 'alerting';

// 連 3 次失敗（間隔 20 秒）才算故障，避免單次網路抖動誤報。回傳最後一次狀態碼，0 = 連不上或逾時。
async function probe(env, fetcher, sleep) {
  let code;
  for (let i = 1; i <= 3; i++) {
    try {
      const res = await fetcher(URL_READYZ, {
        headers: { 'X-Monitor-Key': env.MONITOR_KEY },
        redirect: 'manual',
        signal: AbortSignal.timeout(10_000),
      });
      code = res.status;
    } catch {
      code = 0;
    }
    if (code === 200) break;
    console.warn(`attempt ${i}: HTTP ${code}`);
    if (i < 3) await sleep(20_000);
  }
  return code;
}

export async function check(env, fetcher = fetch, sleep = (ms) => new Promise((r) => setTimeout(r, ms))) {
  const code = await probe(env, fetcher, sleep);
  const up = code === 200;

  let alerting;
  try {
    alerting = (await env.STATE.get(FLAG)) !== null;
  } catch (e) {
    console.error('KV 讀取失敗', e);
    if (up) return;
    alerting = false; // 寧可重複寄，不可漏寄
  }
  if (up !== alerting) return; // 狀態沒變

  // 寄信成功才改旗標：寄失敗就讓本次執行失敗，下一輪重試。
  await env.EMAIL.send({
    from: 'uptime@wishly.tw',
    to: env.ALERT_TO,
    subject: up ? '[Wishly] /readyz 已恢復' : `[Wishly] /readyz 故障（HTTP ${code}）`,
    text: `${URL_READYZ}
HTTP ${code}
時間：${new Date().toISOString()}

403 = MONITOR_KEY 與 WAF 規則不一致
503 = DB 連不到
0 / 52x = 伺服器或 Tunnel 掛了
`,
  });
  if (up) await env.STATE.delete(FLAG);
  else await env.STATE.put(FLAG, '1');
}

export default {
  async scheduled(_event, env) {
    await check(env);
  },
};
