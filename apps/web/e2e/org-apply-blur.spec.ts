import { expect, test } from '@playwright/test'
import { loginBrowser, registerUser, uid } from './helpers'

// 統編檢查碼：權重 1,2,1,2,1,2,4,1，各積的數字和可被 5 整除
function taxId(): string {
  const w = [1, 2, 1, 2, 1, 2, 4, 1]
  for (;;) {
    const s = String(Math.floor(Math.random() * 1e8)).padStart(8, '0')
    const sum = [...s].reduce((a, c, i) => { const p = Number(c) * w[i]!; return a + Math.floor(p / 10) + (p % 10) }, 0)
    if (sum % 5 === 0) return s
  }
}

// 申請精靈：欄位只聚焦再 Tab 離開（沒輸入）不該送請求、也不該出現錯誤；
// 清空原本有值的選填欄位則要成功（存成 NULL）
test('申請精靈：欄位失焦沒改值不送請求，清空選填欄位可存檔', async ({ browser }) => {
  const u = await registerUser({ tag: 'orgblur' })
  const ctx = await browser.newContext()
  await loginBrowser(ctx, u)
  const p = await ctx.newPage()
  const bad: string[] = []
  const patches: string[] = []
  p.on('response', async (r) => {
    if (r.request().method() === 'PATCH' && /\/orgs\//.test(r.url())) {
      patches.push(r.request().postData() ?? '')
      if (r.status() >= 400) bad.push(`${r.status()} ${r.request().postData()} ${await r.text().catch(() => '')}`)
    }
  })
  await p.goto('/org/apply')
  await p.getByLabel('組織全名', { exact: false }).fill(`E2E 申請 ${uid()}`)
  await p.getByLabel('對外顯示名稱').fill('E2E 申請')
  await p.getByLabel('組織類型').selectOption('association')
  await p.getByLabel('統一編號', { exact: false }).fill(taxId())
  await p.getByLabel('立案字號').fill('R-1')
  await p.getByLabel('主管機關').fill('內政部')
  await p.locator('section:visible h2').first().click()
  await p.getByRole('button', { name: '下一步' }).click() // 建立草稿
  await expect(p.getByText('步驟 2/4')).toBeVisible()

  const tabThrough = async () => {
    const inputs = p.locator('section:visible input:not([type=file]), section:visible textarea, section:visible select')
    const n = await inputs.count()
    for (let i = 0; i < n; i++) {
      const el = inputs.nth(i)
      if (!(await el.isVisible()) || !(await el.isEnabled())) continue
      await el.focus()
      await p.keyboard.press('Tab')
      await p.waitForTimeout(150)
    }
  }
  // 第 2 步
  await tabThrough()
  expect(bad).toEqual([])
  expect(patches).toEqual([]) // 值沒變就不送
  await expect(p.locator('.c-err')).toHaveCount(0)

  // 選填欄位填值存檔後再清空，要成功
  const title = p.getByLabel('聯絡窗口職稱', { exact: false })
  await title.fill('理事')
  await p.locator('section:visible h2').first().click()
  await expect.poll(() => patches.length).toBe(1)
  await title.fill('')
  await p.locator('section:visible h2').first().click()
  await expect.poll(() => patches.length).toBe(2)
  await expect(p.locator('.c-err')).toHaveCount(0)
  expect(bad).toEqual([])
  await ctx.close()
})
