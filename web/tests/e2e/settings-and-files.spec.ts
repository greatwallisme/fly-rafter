import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import type { Page } from '@playwright/test'

async function openAppearance(page: Page): Promise<void> {
  await page.getByRole('button', { name: '更多' }).click()
  await page.getByRole('menuitem', { name: '设置' }).click()
  const overlay = page.getByTestId('settings-overlay')
  await expect(overlay).toBeVisible({ timeout: 30_000 })
  await overlay.getByRole('tab', { name: '外观' }).click()
}

test('settings: appearance changes take effect and persist over reload', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await openAppearance(page)
    const overlay = page.getByTestId('settings-overlay')
    await overlay.getByRole('button', { name: '深色', exact: true }).click()
    await expect(page.locator('body')).toHaveAttribute('data-ds-dark-theme', '')
    await overlay.getByLabel('正文字号').fill('16')
    await expect.poll(() => page.locator('body').evaluate(element => getComputedStyle(element.ownerDocument.documentElement).getPropertyValue('--dsh-content-font-size').trim())).toBe('16px')
    await page.getByRole('button', { name: '关闭设置', exact: true }).click()
    await page.reload()
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('body')).toHaveAttribute('data-ds-dark-theme', '')
    await openAppearance(page)
    await expect(page.getByTestId('settings-overlay').getByLabel('正文字号')).toHaveValue('16')
    await page.getByTestId('settings-overlay').getByRole('button', { name: '浅色', exact: true }).click()
    await expect(page.locator('body')).not.toHaveAttribute('data-ds-dark-theme', '')
  } finally {
    await host.stop()
  }
})
