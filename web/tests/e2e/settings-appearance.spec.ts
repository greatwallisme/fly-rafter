/**
 * LEDGER settings-appearance through a real browser: the theme cube group sets
 * the preference, the selected cube flips its aria-pressed, the document theme
 * follows, and the choice survives a reload (it is stored in this browser, not
 * the kernel doc — the section copy promises exactly that).
 *
 * A green test must prove the theme actually changed the document and persisted
 * — not that the cube exists. The reload assertion is the persistence claim.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

async function openAppearance(page: import('@playwright/test').Page) {
  await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
  await page.getByRole('button', { name: '更多' }).click()
  await page.getByRole('menuitem', { name: '设置' }).click()
  const overlay = page.getByTestId('settings-overlay')
  await expect(overlay).toBeVisible({ timeout: 30_000 })
  await overlay.getByRole('tab', { name: '通用' }).click()
  await expect(overlay.getByRole('group', { name: '主题' })).toBeVisible({ timeout: 15_000 })
  return overlay
}

test('appearance: choosing dark flips the cube and the document theme, and persists across reload', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    let overlay = await openAppearance(page)
    const group = overlay.getByRole('group', { name: '主题' })

    // Pick 深色: its aria-pressed flips true and the other cubes go false.
    const dark = group.getByRole('button', { name: '深色' })
    const light = group.getByRole('button', { name: '浅色' })
    await dark.click()
    await expect(dark).toHaveAttribute('aria-pressed', 'true')
    await expect(light).toHaveAttribute('aria-pressed', 'false')

    // The document theme follows: the body carries the resolved dark marker
    // (theme.ts toggles the attribute and names the source on the root).
    await expect(page.locator('body')).toHaveAttribute('data-ds-dark-theme', '')
    await expect(page.locator('html')).toHaveAttribute('data-ds-theme-source', 'dark')

    // Persist: a reload keeps 深色 selected (stored in this browser).
    await page.reload()
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    overlay = await openAppearance(page)
    await expect(overlay.getByRole('group', { name: '主题' }).getByRole('button', { name: '深色' }))
      .toHaveAttribute('aria-pressed', 'true', { timeout: 15_000 })
    const work = overlay.getByRole('combobox', { name: '工作步骤展示' })
    await expect(work).toHaveValue('detailed')
    await work.selectOption('verbose')
    await expect(work).toHaveValue('verbose')
    await expect.poll(() => page.evaluate(() => localStorage.getItem('fr-chat-transcript-view'))).toBe('verbose')
    const coding = overlay.getByRole('switch', { name: '显示编程视图' })
    await expect(coding).toHaveAttribute('aria-checked', 'true')
    await coding.click()
    await expect(coding).toHaveAttribute('aria-checked', 'false')
    await overlay.getByRole('button', { name: '关闭设置' }).click()
    await expect(page.getByRole('tab', { name: '轨迹' })).toHaveCount(0)
    await page.reload()
    overlay = await openAppearance(page)
    await expect(overlay.getByRole('combobox', { name: '工作步骤展示' })).toHaveValue('verbose')
    await expect(overlay.getByRole('switch', { name: '显示编程视图' })).toHaveAttribute('aria-checked', 'false')
    await overlay.getByRole('button', { name: '关闭设置' }).click()
    await page.evaluate(() => window.scrollTo(0, 0))
    await page.screenshot({ path: 'tmp/fr-shots/general-preferences.png', fullPage: true })
    await page.getByRole('button', { name: '更多' }).click()
    await page.getByRole('menuitem', { name: '设置' }).click()
    overlay = page.getByTestId('settings-overlay')
    await overlay.getByRole('tab', { name: '通用' }).click()
    await overlay.getByRole('switch', { name: '显示编程视图' }).click()
    await overlay.getByRole('button', { name: '关闭设置' }).click()
    await expect(page.getByRole('tab', { name: '轨迹' })).toBeVisible()
  } finally {
    await host.stop()
  }
})