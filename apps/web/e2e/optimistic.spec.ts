// 樂觀更新：寫入請求被卡住時畫面就已是新狀態；放行（真後端）後維持，回 500 則還原並顯示錯誤。
import { expect, test, type Page } from '@playwright/test'
import { createList, loginBrowser, registerUser, sql, uid, type User } from './helpers'
import { hydrated } from './support/hydrate'
import { API, WEB } from './support/env'

const ERR = /E2E 故意失敗|系統暫時發生問題/

/** 只攔指定 method + API 路徑（其他放行），由測試決定何時放行或回 500。放行後之後的同類請求直接通過。 */
async function hold(page: Page, method: string, path: RegExp) {
  let open!: (ok: boolean) => void
  const gate = new Promise<boolean>(r => { open = r })
  let hits = 0
  const match = (u: URL) => u.origin === new URL(API).origin && path.test(u.pathname)
  await page.route(match, async (route) => {
    if (route.request().method() !== method) return route.fallback()
    hits++
    if (await gate) return route.continue()
    await route.fulfill({
      status: 500,
      headers: { 'access-control-allow-origin': WEB, 'access-control-allow-credentials': 'true' },
      contentType: 'application/problem+json',
      body: JSON.stringify({ type: 'about:blank', title: 'E2E', status: 500, code: 'INTERNAL_ERROR', detail: 'E2E 故意失敗' }),
    })
  })
  const settle = async (ok: boolean) => {
    await expect.poll(() => hits, { message: `${method} ${path} 沒有送出` }).toBeGreaterThan(0)
    const res = page.waitForResponse(r => r.request().method() === method && match(new URL(r.url())))
    open(ok)
    await res
  }
  return {
    release: () => settle(true),
    fail: async () => { await settle(false); await page.unroute(match) },
  }
}
const FAST = { timeout: 2_000 } // 請求還卡著：畫面必須不等回應就改好
const ok = async (r: import('@playwright/test').APIResponse) => { expect(r.ok(), await r.text()).toBe(true); return r }
const userId = async (u: User) => (await (await u.api.get('me')).json()).id as string
const reload = async (page: Page) => { await page.reload(); await hydrated(page) }

test('通知：點未讀立即跳頁並減少未讀；全部已讀立即清零；失敗還原', async ({ page, context }) => {
  const u = await registerUser({ tag: 'opt-n' })
  await loginBrowser(context, u)
  const id = await userId(u)
  sql(`INSERT INTO notifications (user_id, channel, kind, payload) VALUES
    ('${id}', 'email', 'auth.password_changed', '{}'::jsonb),
    ('${id}', 'email', 'owner.funded', '{"title":"樂觀乙","item":"樂觀乙"}'::jsonb)`)
  await page.goto('/dashboard'); await hydrated(page)
  const bell = page.getByRole('button', { name: /^通知/ })
  await expect(bell).toHaveAttribute('aria-label', /2 則未讀/, { timeout: 15_000 })
  const openItem = async () => {
    await bell.click()
    await page.locator('.c-bell-pop li button', { hasText: '密碼' }).click()
  }

  await test.step('B 單則已讀失敗：先跳頁減一，失敗後回到 2 則', async () => {
    const h = await hold(page, 'POST', /\/me\/notifications\/[^/]+\/read$/)
    await openItem()
    await expect(page).toHaveURL(/\/settings$/, FAST)
    await expect(bell).toHaveAttribute('aria-label', /1 則未讀/, FAST)
    await h.fail() // 使用者已導頁：設計上只還原未讀，不顯示錯誤
    await expect(bell).toHaveAttribute('aria-label', /2 則未讀/)
    await page.goto('/dashboard'); await hydrated(page)
    await expect(bell).toHaveAttribute('aria-label', /2 則未讀/)
  })

  await test.step('A 單則已讀成功', async () => {
    const h = await hold(page, 'POST', /\/me\/notifications\/[^/]+\/read$/)
    await openItem()
    await expect(page).toHaveURL(/\/settings$/, FAST)
    await expect(bell).toHaveAttribute('aria-label', /1 則未讀/, FAST)
    await h.release()
    await expect(bell).toHaveAttribute('aria-label', /1 則未讀/)
    await reload(page)
    await expect(bell).toHaveAttribute('aria-label', /1 則未讀/)
  })

  await page.goto('/me/notifications'); await hydrated(page)
  const all = page.getByRole('main').getByRole('button', { name: '全部標為已讀' })
  const unreadRows = page.locator('.c-inbox li.unread')
  await expect(unreadRows).toHaveCount(1)

  await test.step('B 全部已讀失敗：立即清零後還原並顯示錯誤', async () => {
    const h = await hold(page, 'POST', /\/me\/notifications\/read-all$/)
    await all.click()
    await expect(unreadRows).toHaveCount(0, FAST)
    await expect(bell).not.toHaveAttribute('aria-label', /未讀/, FAST)
    await h.fail()
    await expect(unreadRows).toHaveCount(1)
    await expect(bell).toHaveAttribute('aria-label', /1 則未讀/)
    await expect(page.getByRole('main').getByRole('alert')).toContainText(ERR)
    await reload(page)
    await expect(unreadRows).toHaveCount(1)
  })

  await test.step('A 全部已讀成功', async () => {
    const h = await hold(page, 'POST', /\/me\/notifications\/read-all$/)
    await all.click()
    await expect(unreadRows).toHaveCount(0, FAST)
    await expect(bell).not.toHaveAttribute('aria-label', /未讀/, FAST)
    await h.release()
    await reload(page)
    await expect(page.locator('.c-inbox li')).toHaveCount(2)
    await expect(unreadRows).toHaveCount(0)
    await expect(bell).not.toHaveAttribute('aria-label', /未讀/)
  })
  await u.api.dispose()
})

test('好友：接受邀請、取消送出的申請立即反映；失敗還原', async ({ page, context }) => {
  const me = await registerUser({ tag: 'opt-f' }), from = await registerUser({ tag: 'opt-f1' }), to = await registerUser({ tag: 'opt-f2' })
  await ok(await from.api.post('friends/requests', { data: { to: await userId(me) } }))
  await ok(await me.api.post('friends/requests', { data: { to: await userId(to) } }))
  await loginBrowser(context, me)
  await page.goto('/friends'); await hydrated(page)
  const incoming = page.locator('.c-row', { hasText: from.name }).getByRole('button', { name: '接受' })
  const outgoing = page.locator('.c-row', { hasText: to.name }).getByRole('button', { name: '取消邀請' })
  const count = (n: number) => page.getByRole('heading', { name: `我的好友（${n}）` })
  const alert = page.getByRole('main').getByRole('alert')
  await expect(incoming).toBeVisible()
  await expect(outgoing).toBeVisible()

  await test.step('B 接受失敗', async () => {
    const h = await hold(page, 'POST', /\/friends\/requests\/[^/]+\/accept$/)
    await incoming.click()
    await expect(incoming).toHaveCount(0, FAST)
    await expect(count(1)).toBeVisible(FAST)
    await h.fail()
    await expect(incoming).toBeVisible()
    await expect(count(1)).toHaveCount(0)
    await expect(alert).toContainText(ERR)
    await reload(page)
    await expect(incoming).toBeVisible()
    await expect(count(1)).toHaveCount(0)
  })

  await test.step('B 取消申請失敗', async () => {
    const h = await hold(page, 'DELETE', /\/friends\/requests\/[^/]+$/)
    await outgoing.click()
    await expect(outgoing).toHaveCount(0, FAST)
    await h.fail()
    await expect(outgoing).toBeVisible()
    await expect(alert).toContainText(ERR)
    await reload(page)
    await expect(outgoing).toBeVisible()
  })

  await test.step('A 接受成功', async () => {
    const h = await hold(page, 'POST', /\/friends\/requests\/[^/]+\/accept$/)
    await incoming.click()
    await expect(incoming).toHaveCount(0, FAST)
    await expect(count(1)).toBeVisible(FAST)
    await h.release()
    await expect(count(1)).toBeVisible()
    await reload(page)
    await expect(count(1)).toBeVisible()
    await expect(incoming).toHaveCount(0)
  })

  await test.step('A 取消申請成功', async () => {
    const h = await hold(page, 'DELETE', /\/friends\/requests\/[^/]+$/)
    await outgoing.click()
    await expect(outgoing).toHaveCount(0, FAST)
    await h.release()
    await reload(page)
    await expect(count(1)).toBeVisible()
    await expect(outgoing).toHaveCount(0)
  })
  await Promise.all([me, from, to].map(x => x.api.dispose()))
})

test('清單編輯：上下移立即換位、連按順序正確、排序後可直接編輯；失敗還原', async ({ page, context }) => {
  const u = await registerUser({ tag: 'opt-l' })
  const list = await createList(u, { items: [{ title: '甲' }, { title: '乙' }, { title: '丙' }] })
  await loginBrowser(context, u)
  await page.goto(`/lists/${list.id}/edit`); await hydrated(page)
  const names = page.locator('.ed-item strong')
  const card = (t: string) => page.locator('.ed-item', { has: page.locator('strong', { hasText: t }) })
  const down = (t: string) => card(t).getByRole('button', { name: '下移' }).click()
  const up = (t: string) => card(t).getByRole('button', { name: '上移' }).click()
  const server = async () => (await (await u.api.get(`wishlists/${list.id}`)).json()).items.map((i: any) => i.title)
  await expect(names).toHaveText(['甲', '乙', '丙'])

  await test.step('B 排序失敗', async () => {
    const h = await hold(page, 'POST', /\/items\/reorder$/)
    await down('甲')
    await expect(names).toHaveText(['乙', '甲', '丙'], FAST)
    await h.fail()
    await expect(names).toHaveText(['甲', '乙', '丙'])
    await expect(page.getByRole('main').getByRole('alert')).toContainText(ERR)
    await reload(page)
    await expect(names).toHaveText(['甲', '乙', '丙'])
  })

  await test.step('A 連按兩次（下移）＋一次上移，放行後順序正確', async () => {
    const h = await hold(page, 'POST', /\/items\/reorder$/)
    await down('甲')
    await expect(names).toHaveText(['乙', '甲', '丙'], FAST)
    await down('甲')
    await expect(names).toHaveText(['乙', '丙', '甲'], FAST)
    await up('丙')
    await expect(names).toHaveText(['丙', '乙', '甲'], FAST)
    await h.release()
    await expect.poll(server).toEqual(['丙', '乙', '甲'])
    await expect(names).toHaveText(['丙', '乙', '甲'])
  })

  await test.step('不重新整理，直接編輯剛排序的品項可儲存（真後端）', async () => {
    await card('甲').getByRole('button', { name: '編輯' }).click()
    const sheet = page.getByRole('dialog', { name: /編輯/ })
    await sheet.getByLabel('名稱（必填）').fill('甲改')
    const [res] = await Promise.all([
      page.waitForResponse(r => r.request().method() === 'PATCH' && /\/items\/[^/]+$/.test(new URL(r.url()).pathname)),
      sheet.getByRole('button', { name: '儲存品項' }).click(),
    ])
    expect(res.status(), await res.text()).toBe(200)
    expect(res.request().postDataJSON().expected_updated_at).toBeTruthy() // 有帶版本，衝突檢查是開著的
    await expect(sheet).toBeHidden()
    await expect(page.getByText('已在其他地方被修改')).toHaveCount(0)
    await reload(page)
    await expect(names).toHaveText(['丙', '乙', '甲改'])
  })
  await u.api.dispose()
})

test('儀表板：取消封存立即移除；失敗插回原位', async ({ page, context }) => {
  const u = await registerUser({ tag: 'opt-d' })
  const titles: string[] = [], ids: string[] = []
  for (const n of ['一', '二', '三']) {
    const l = await createList(u, { title: `封存${n} ${uid()}` })
    await ok(await u.api.delete(`wishlists/${l.id}`))
    titles.unshift(l.title); ids.unshift(l.id) // 列表新的在前
  }
  await loginBrowser(context, u)
  const names = page.locator('.dsh-title')
  const showArchived = async () => {
    await page.getByRole('button', { name: '已封存的清單' }).click()
  }
  const unarchive = () => page.locator('article.dsh', { hasText: titles[1]! }).getByRole('button', { name: '取消封存' }).click()
  await page.goto('/dashboard'); await hydrated(page)
  await showArchived()
  await expect(names).toHaveText(titles)
  const path = new RegExp(`/wishlists/${ids[1]}$`)

  await test.step('B 失敗插回中間', async () => {
    const h = await hold(page, 'PATCH', path)
    await unarchive()
    await expect(names).toHaveText([titles[0]!, titles[2]!], FAST)
    await h.fail()
    await expect(names).toHaveText(titles)
    await expect(page.locator('article.dsh', { hasText: titles[1]! }).getByRole('alert')).toContainText(ERR)
    await reload(page); await showArchived()
    await expect(names).toHaveText(titles)
  })

  await test.step('A 成功', async () => {
    const h = await hold(page, 'PATCH', path)
    await unarchive()
    await expect(names).toHaveText([titles[0]!, titles[2]!], FAST)
    await h.release()
    await expect(names).toHaveText([titles[0]!, titles[2]!])
    await reload(page)
    await expect(names).toHaveText([titles[1]!]) // 一般列表有它
    await showArchived()
    await expect(names).toHaveText([titles[0]!, titles[2]!])
  })
  await u.api.dispose()
})

test('設定：通知偏好開關立即切換；失敗彈回', async ({ page, context }) => {
  const u = await registerUser({ tag: 'opt-s' })
  await loginBrowser(context, u)
  await page.goto('/settings'); await hydrated(page)
  const sw = page.locator('.st-notify[role=group]').nth(1).locator('input[type=checkbox]').nth(1) // 禮物類 Email
  await expect(sw).toBeChecked()

  await test.step('B 失敗彈回', async () => {
    const h = await hold(page, 'PATCH', /\/me$/)
    await sw.click()
    await expect(sw).not.toBeChecked(FAST)
    await h.fail()
    await expect(sw).toBeChecked()
    await expect(page.getByRole('main').getByRole('alert')).toContainText(ERR)
    await reload(page)
    await expect(sw).toBeChecked()
  })

  await test.step('A 成功', async () => {
    const h = await hold(page, 'PATCH', /\/me$/)
    await sw.click()
    await expect(sw).not.toBeChecked(FAST)
    await h.release()
    await expect(sw).not.toBeChecked()
    await reload(page)
    await expect(sw).not.toBeChecked()
  })
  await u.api.dispose()
})

test('組織成員：停用與改角色立即反映；失敗還原', async ({ page, context }) => {
  const owner = await registerUser({ tag: 'opt-o' }), a = await registerUser({ tag: 'opt-oa' }), b = await registerUser({ tag: 'opt-ob' })
  const [ownerId, aId, bId] = [await userId(owner), await userId(a), await userId(b)]
  const name = `E2E 組織 ${uid()}`
  const orgId = sql(`INSERT INTO organizations (slug, legal_name, display_name, org_type, tax_id, registration_no, authority, rep_name, contact_name, contact_phone_enc, public_email, verification_status, verified_at, created_by)
    VALUES (substr(md5(random()::text), 1, 10), '${name}', '${name}', 'association', lpad((floor(random()*1e8))::text, 8, '0'), 'R-1', '內政部', '王', '王', '\\x00', 'o@example.com', 'verified', now(), '${ownerId}') RETURNING id`).split('\n')[0]!
  sql(`INSERT INTO org_members (org_id, user_id, role) VALUES ('${orgId}', '${ownerId}', 'owner'), ('${orgId}', '${aId}', 'volunteer'), ('${orgId}', '${bId}', 'volunteer')`)
  await loginBrowser(context, owner)
  await page.goto(`/orgs/${orgId}/members`); await hydrated(page)
  const rowA = page.getByTestId(`member-${aId}`), rowB = page.getByTestId(`member-${bId}`)
  const role = rowB.getByRole('combobox')
  const enable = rowA.getByRole('button', { name: '啟用' })
  const disable = async () => {
    await rowA.getByRole('button', { name: '停用' }).click()
    await page.getByRole('dialog').getByRole('button', { name: '確認' }).click()
  }
  await expect(role).toHaveValue('volunteer')

  await test.step('B 停用失敗', async () => {
    const h = await hold(page, 'PATCH', new RegExp(`/members/${aId}$`))
    await disable()
    await expect(enable).toBeVisible(FAST)
    await expect(page.getByRole('dialog')).toHaveCount(0, FAST)
    await h.fail()
    await expect(enable).toHaveCount(0)
    await expect(rowA.getByRole('button', { name: '停用' })).toBeVisible()
    await expect(rowA.getByRole('alert')).toContainText(ERR)
    await reload(page)
    await expect(rowA.getByRole('button', { name: '停用' })).toBeVisible()
  })

  await test.step('B 改角色失敗', async () => {
    const h = await hold(page, 'PATCH', new RegExp(`/members/${bId}$`))
    await role.selectOption('coordinator')
    await expect(role).toHaveValue('coordinator', FAST)
    await h.fail()
    await expect(role).toHaveValue('volunteer')
    await expect(rowB.getByRole('alert')).toContainText(ERR)
    await reload(page)
    await expect(role).toHaveValue('volunteer')
  })

  await test.step('A 停用與改角色成功', async () => {
    const h = await hold(page, 'PATCH', /\/members\/[^/]+$/)
    await disable()
    await expect(enable).toBeVisible(FAST)
    await role.selectOption('coordinator')
    await expect(role).toHaveValue('coordinator', FAST)
    await h.release()
    await expect.poll(() => sql(`SELECT count(*) FROM org_members WHERE org_id = '${orgId}' AND ((user_id = '${aId}' AND disabled_at IS NOT NULL) OR (user_id = '${bId}' AND role = 'coordinator'))`)).toBe('2')
    await reload(page)
    await expect(enable).toBeVisible()
    await expect(role).toHaveValue('coordinator')
  })
  await Promise.all([owner, a, b].map(x => x.api.dispose()))
})
