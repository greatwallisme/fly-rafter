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
  await overlay.getByRole('tab', { name: '外观' }).click()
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
  } finally {
    await host.stop()
  }
})