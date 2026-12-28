import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { acknowledgeReloadConnectionLoss, expectNoFailures } from './fixtures/observers'
import type { Page } from '@playwright/test'

async function openTerminal(page: Page): Promise<void> {
  await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
  await page.locator('#brandNewSession').click()
  await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
  await page.getByRole('button', { name: '打开右侧栏' }).click()
  await page.locator('#rightDock [data-right-dock-guide-entry="terminal"]').click()
  await expect(page.locator('#rightDock .termRoot')).toBeVisible({ timeout: 30_000 })
  // The guide's terminal entry auto-creates one terminal; wait for its tab
  // instead of clicking "新建终端" (which would create a second terminal and
  // make the post-reload restore pick the wrong one).
  await expect(page.locator('#rightDock .dkTab')).toHaveCount(1, { timeout: 30_000 })
}

test('terminal: real PTY takes input, emits output, and recovers the same tab across reload', async ({ page, obs }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await openTerminal(page)
    const screen = page.locator('[role="terminal"][aria-label="终端"]')
    const rows = page.locator('#rightDock .xterm-rows')
    await screen.focus()
    await screen.pressSequentially('printf PTY_E2E_OK')
    await screen.press('Enter')
    await expect(rows).toContainText('PTY_E2E_OK', { timeout: 30_000 })
    const persisted = await page.evaluate(() => JSON.stringify(Object.entries(localStorage).filter(([key]) => key.startsWith('fr.sidebar-right.v1'))))
    await expect.poll(() => persisted).toContain('bySession')
    await page.reload()
    await expect(page.locator('#rightDock .termRoot')).toBeVisible({ timeout: 30_000 })
    const reconnect = page.getByRole('button', { name: '重新连接', exact: true })
    if (await reconnect.count()) {
      await reconnect.click()
    } else {
      await expect(page.locator('.termStatus')).not.toContainText('连接已断开')
    }
    await expect(rows).toContainText('PTY_E2E_OK', { timeout: 30_000 })
    await expect(page.getByRole('button', { name: '重新连接', exact: true })).toHaveCount(0)
    await screen.focus()
    await screen.pressSequentially('printf RELOAD_ANSWER_OK')
    await screen.press('Enter')
    await expect(rows).toContainText('RELOAD_ANSWER_OK', { timeout: 30_000 })
    await expect(page.getByRole('button', { name: '重新连接', exact: true })).toHaveCount(0)
    acknowledgeReloadConnectionLoss(obs)
    expectNoFailures(obs)
    await page.close()
  } finally {
    await host.stop()
  }
})
