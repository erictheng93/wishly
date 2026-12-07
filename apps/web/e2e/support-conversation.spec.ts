import { expect, test } from '@playwright/test'
import { newEmail, waitForMail } from './helpers'

test('訪客從信箱驗證工單後，可以追加訊息並下載附件', async ({ page }) => {
  const email = newEmail('support')
  await page.goto('/support')
  const form = page.getByTestId('support-form')
  await form.getByTestId('email').fill(email)
  await form.getByTestId('body').fill('想確認收據')
  await form.getByRole('button', { name: '送出', exact: true }).click()
  await expect(page.getByTestId('sent')).toContainText('工單編號')
  await page.getByRole('button', { name: '寄送驗證連結' }).click()
  const mail = await waitForMail(email)
  const link = mail.text.trim().split(/\s+/).at(-1)!
  await page.goto(link)
  await expect(page.getByText('想確認收據', { exact: true })).toBeVisible()
  await expect(page).not.toHaveURL(/support_proof=/)
  await page.getByRole('button', { name: '查看對話' }).click()
  await page.getByLabel('新增訊息').fill('這是收據')
  await page.locator('input[type=file]').setInputFiles({
    name: 'receipt.png', mimeType: 'image/png',
    buffer: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=', 'base64'),
  })
  await page.getByRole('button', { name: '送出', exact: true }).click()
  await expect(page.getByText('這是收據', { exact: true })).toBeVisible()
  const download = page.waitForEvent('download')
  await page.getByRole('button', { name: '下載附件' }).click()
  expect((await download).suggestedFilename()).toBe('receipt.png')
})
