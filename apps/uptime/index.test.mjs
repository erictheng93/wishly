import assert from 'node:assert/strict';
import { test } from 'node:test';
import { check } from './index.mjs';

// codes 依序回傳（最後一個重複使用）；0 代表連線失敗。
function setup() {
  const mails = [];
  const kv = new Map();
  const env = {
    MONITOR_KEY: 'k',
    ALERT_TO: 'ops@example.com',
    STATE: {
      get: async (k) => kv.get(k) ?? null,
      put: async (k, v) => void kv.set(k, v),
      delete: async (k) => void kv.delete(k),
    },
    EMAIL: { send: async (m) => void mails.push(m) },
  };
  const sleeps = [];
  const run = (...codes) =>
    check(
      env,
      async (url, init) => {
        assert.equal(url, 'https://api.wishly.tw/readyz');
        assert.equal(init.headers['X-Monitor-Key'], 'k');
        assert.equal(init.redirect, 'manual');
        const code = codes.length > 1 ? codes.shift() : codes[0];
        if (code === 0) throw new Error('network');
        return { status: code };
      },
      async (ms) => void sleeps.push(ms),
    );
  return { env, kv, mails, sleeps, run };
}

test('正常不寄', async () => {
  const s = setup();
  await s.run(200);
  assert.equal(s.mails.length, 0);
  assert.equal(s.kv.size, 0);
});

test('首次故障寄一封，持續故障不重寄，恢復寄一封並清旗標', async () => {
  const s = setup();
  await s.run(503);
  assert.deepEqual(s.sleeps, [20_000, 20_000]);
  assert.equal(s.mails.length, 1);
  assert.equal(s.mails[0].to, 'ops@example.com');
  assert.equal(s.mails[0].from, 'uptime@wishly.tw');
  assert.match(s.mails[0].text, /HTTP 503/);
  await s.run(0);
  assert.equal(s.mails.length, 1);
  await s.run(200);
  assert.equal(s.mails.length, 2);
  assert.match(s.mails[1].subject, /已恢復/);
  assert.equal(s.kv.size, 0);
});

test('短暫失敗後成功不寄', async () => {
  const s = setup();
  await s.run(0, 502, 200);
  assert.equal(s.mails.length, 0);
});

test('寄信失敗不改旗標且 reject', async () => {
  const s = setup();
  const send = s.env.EMAIL.send;
  const fail = async () => {
    throw new Error('send failed');
  };
  s.env.EMAIL.send = fail;
  await assert.rejects(s.run(503), /send failed/);
  assert.equal(s.kv.size, 0);

  s.env.EMAIL.send = send;
  await s.run(503);
  s.env.EMAIL.send = fail;
  await assert.rejects(s.run(200), /send failed/);
  assert.equal(s.kv.size, 1); // 恢復信下一輪重試
});

test('KV 讀取失敗：故障仍寄、正常不寄', async () => {
  const s = setup();
  s.env.STATE.get = async () => {
    throw new Error('kv');
  };
  await s.run(200);
  assert.equal(s.mails.length, 0);
  await s.run(503);
  assert.equal(s.mails.length, 1);
});
