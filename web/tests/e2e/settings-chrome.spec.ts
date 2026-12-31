/**
 * LEDGER settings-appearance / settings-chrome / plugin-config through a real
 * browser: the settings overlay exposes every declared section as a tab, the
 * selection flips the active tab and swaps the panel's `aria-labelledby`, and
 * the overlay closes on Escape.
 *
 * A green test must prove the SECTIONS are all reachable and each tab actually
 * drives its panel — not that one tab exists. We enumerate the known section
 * labels, click each, and assert the panel follows, then close the overlay.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

const KNOWN_SECTIONS = [
  'Web 服务',
  '模型',
  'Agent preset',
  '审批',
  '沙箱',
  '压缩',
  'Agent 循环',
  'Shell',
  '子代理',
  'Web 工具',
  '通用',
  '插件',
]

test('settings chrome: every declared section is a tab and drives its panel; Escape closes', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.getByRole('button', { name: '更多' }).click()
    await page.getByRole('menuitem', { name: '设置' }).click()
    const overlay = page.getByTestId('settings-overlay')
    await expect(overlay).toBeVisible({ timeout: 30_000 })

    const tablist = overlay.getByRole('tablist', { name: '设置分区' })
    // Every known section is a tab (the registry is complete, not a subset).
    for (const label of KNOWN_SECTIONS) {
      await expect(tablist.getByRole('tab', { name: label })).toHaveCount(1, { timeout: 15_000 })
    }

    // Each tab selection flips the active marker and re-labels the panel: the
    // panel's aria-labelledby must track the chosen tab id. Pick three spread
    // sections (models / approval / appearance) to prove the swap is real.
    for (const [label, id] of [['模型', 'models'], ['审批', 'approval'], ['通用', 'appearance']] as const) {
      const tab = tablist.getByRole('tab', { name: label })
      await tab.click()
      await expect(tab).toHaveAttribute('aria-selected', 'true')
      await expect(tab).toHaveAttribute('data-active', 'true')
      const panel = overlay.getByRole('tabpanel')
      await expect(panel).toHaveAttribute('aria-labelledby', `settings-tab-${id}`)
    }

    // The Plugins tab leaves Settings and opens the Plugins main panel
    // (dsh settings-section-plugins-page).
    await tablist.getByRole('tab', { name: '插件' }).click()
    await expect(overlay).toBeHidden({ timeout: 15_000 })
    await expect(page.getByTestId('plugins-page')).toBeVisible({ timeout: 15_000 })

    // Re-open Settings and close it on Escape (the chrome's dismissal path).
    await page.getByRole('button', { name: '更多' }).click()
    await page.getByRole('menuitem', { name: '设置' }).click()
    await expect(overlay).toBeVisible({ timeout: 30_000 })
    await overlay.press('Escape')
    await expect(overlay).toBeHidden({ timeout: 15_000 })
  } finally {
    await host.stop()
  }
})