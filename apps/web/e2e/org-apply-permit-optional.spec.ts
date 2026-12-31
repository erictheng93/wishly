import { expect, test } from '@playwright/test'
import { loginBrowser, makeStaff, registerUser, sql, uid } from './helpers'

// 公益清單開啟：申請時勸募許可選填；無許可組織送審 → staff 看到提示並通過 → 主控台只有公益清單入口
// 截圖固定輸出到 .shots/（不 commit）
const shot = async (p: import('@playwright/test').Page, name: string) => { await p.waitForTimeout(1000); await p.screenshot({ path: `.shots/${name}`, fullPage: true }) }

function taxId(): string {
  const w = [1, 2, 1, 2, 1, 2, 4, 1]
  for (;;) {
    const s = String(Math.floor(Math.random() * 1e8)).padStart(8, '0')
    const sum = [...s].reduce((a, c, i) => { const p = Number(c) * w[i]!; return a + Math.floor(p / 10) + (p % 10) }, 0)
    if (sum % 5 === 0) return s
  }
}
// 欄位 blur 會自動保存並暫時停用按鈕：先點標題讓欄位失焦、等按鈕可按再點
async function nextStep(p: import('@playwright/test').Page) {
  await p.locator('section:visible h2').first().click()
  const btn = p.getByRole('button', { name: '下一步' })
  await expect(btn).toBeEnabled()
  await btn.click()
}
const PDF = { name: 'doc.pdf', mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.4\n%%EOF') }

test('許可選填：無許可組織申請送審 → 後台提示並通過 → 主控台只有公益清單', async ({ browser }) => {
  const staff = await registerUser({ tag: 'optstaff' })
  makeStaff(staff.email)
  const owner = await registerUser({ tag: 'optowner' })
  const ownerId = (await (await owner.api.get('me')).json()).id as string
  const name = `E2E 免許可 ${uid()}`
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await loginBrowser(ctx, owner)
  const p = await ctx.newPage()
  await p.goto('/org/apply')
  await p.getByLabel('組織全名', { exact: false }).fill(name)
  await p.getByLabel('對外顯示名稱').fill(name)
  await p.getByLabel('組織類型').selectOption('association')
  await p.getByLabel('統一編號', { exact: false }).fill(taxId())
  await p.getByLabel('立案字號').fill('R-1')
  await p.getByLabel('主管機關').fill('內政部')
  await nextStep(p)
  await expect(p.getByText('步驟 2/4')).toBeVisible()
  await p.getByLabel('負責人姓名').fill('王')
  await p.getByLabel('聯絡窗口姓名').fill('王')
  await p.getByLabel('聯絡窗口手機', { exact: false }).fill('0912345678')
  await p.getByLabel('公開聯絡 email', { exact: false }).fill('o@example.com')
  await nextStep(p)
  await expect(p.getByText('步驟 3/4')).toBeVisible()

  // 第 3 步：許可選填並有說明（只出現一次）；登記證仍必填
  await expect(p.getByTestId('permit-optional')).toContainText('只能建立公益清單')
  await expect(p.getByText('只能建立公益清單')).toHaveCount(1)
  await nextStep(p)
  await expect(p.getByText('請至少上傳 1 份登記證文件', { exact: true })).toBeVisible()
  // 改副檔名的文字檔被後端退回（pointer /content_type）：留在第 3 步看得到錯誤
  await p.locator('.ap-s3 input[type=file]').first().setInputFiles({ ...PDF, buffer: Buffer.from('plain text') })
  await expect(p.locator('.ap > [role=alert]')).toBeInViewport()
  await expect(p.getByText('步驟 3/4')).toBeVisible()
  await p.locator('.ap-s3 input[type=file]').first().setInputFiles(PDF)
  await expect(p.locator('.ap-s3 li').filter({ hasText: 'application/pdf' })).toBeVisible()
  await shot(p, 'apply-permit-optional.png')

  // 填一半（只有字號）仍被擋
  await p.getByLabel('許可字號').fill('P-HALF')
  await nextStep(p)
  await expect(p.getByText('許可資料還沒填完')).toBeInViewport()
  await expect(p.getByText('步驟 3/4')).toBeVisible()
  await shot(p, 'apply-permit-partial-error.png')

  // 清空後可以不新增許可直接進第 4 步並送審
  await p.getByLabel('許可字號').fill('')
  await nextStep(p)
  await expect(p.getByText('步驟 4/4')).toBeVisible()
  await expect(p.getByText('未提供')).toBeVisible()
  await shot(p, 'apply-review-no-permit.png')
  await p.getByLabel('我保證資料真實，並同意組織條款').check()
  await p.getByRole('button', { name: '送出申請' }).click()
  await expect(p.getByTestId('org-prep')).toBeVisible()
  const orgId = sql(`SELECT id FROM organizations WHERE created_by = '${ownerId}'`)
  expect(sql(`SELECT verification_status FROM organizations WHERE id = '${orgId}'`)).toBe('pending')
  expect(sql(`SELECT count(*) FROM org_permits WHERE org_id = '${orgId}'`)).toBe('0')

  // staff：審核面板有提示，仍可核准
  const sctx = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  await loginBrowser(sctx, staff)
  const sp = await sctx.newPage()
  await sp.goto('/admin/orgs')
  const card = sp.locator(`article[data-org="${orgId}"]`)
  await card.getByRole('button', { name: '檢視' }).click()
  await expect(card.getByTestId('no-permit-hint')).toHaveText('沒有有效許可，通過後只能開公益清單')
  await shot(sp, 'admin-org-no-permit.png')
  await card.getByRole('button', { name: '核准組織', exact: true }).click()
  await sp.getByRole('dialog').getByRole('button', { name: '核准組織', exact: true }).click()
  await expect(sp.getByRole('status').filter({ hasText: '已處理' })).toBeVisible()

  // 通過後：主控台只有公益清單入口
  await p.goto(`/orgs/${orgId}`)
  await expect(p.getByRole('link', { name: '新增公益清單' })).toBeVisible()
  await expect(p.getByRole('link', { name: '新增據點' })).toHaveCount(0)
  await expect(p.getByRole('link', { name: '新增事件' })).toHaveCount(0)
  await ctx.close(); await sctx.close()
})
