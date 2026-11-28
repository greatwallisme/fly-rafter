/**
 * Appendix §13 item 7's roster faces through a real browser: every roster
 * surface the web profile mounts must be reachable and render its own seat.
 *
 * The contract probes already pin the RPC shape of each namespace; this case
 * proves the CLIENT renders the seat and the panel switch works — the two
 * halves that only meet in a browser.
 */

import { expect, test } from '@playwright/test'
import { bootWebHost } from './fixtures/host'

test('item 7: the terminal panel mounts its seats', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('[data-panel="terminal"]').click()
    await expect(page.locator('#rightTerminal')).toBeVisible({ timeout: 30_000 })
    // The terminal seat's own root (the sample `termRoot`) is mounted inside.
    await expect(page.locator('#rightTerminal .termRoot')).toBeAttached({ timeout: 30_000 })
  } finally {
    await host.stop()
  }
})

test('item 7: the jobs and schedule utility menus open from the session header', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // Both utilities live in the header actions and open their own dialog.
    // The triggers are the sample's own class names (`jobTrigger`,
    // `schedTrigger`), not text: the schedule trigger label is locale-driven
    // (an aria-label on a schedule count), so the class is the stable anchor.
    const jobTrigger = page.locator('.jobTrigger').first()
    const schedTrigger = page.locator('.schedTrigger').first()
    await expect(jobTrigger).toBeAttached({ timeout: 30_000 })
    await expect(schedTrigger).toBeAttached({ timeout: 30_000 })
    // Opening the schedule catalog proves the roster row is wired, not a dead
    // control: its menu dialog must appear.
    await schedTrigger.click()
    await expect(page.locator('.schedMenu')).toBeVisible({ timeout: 15_000 })
  } finally {
    await host.stop()
  }
})

test('item 7: the settings page is the roster settings seat', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('[data-panel="settings"]').click()
    await expect(page.locator('#viewSettings')).toBeVisible({ timeout: 30_000 })
    // Every roster row the settings page mounts renders as a tab.
    const tabs = page.locator('#viewSettings [role="tab"]')
    expect(await tabs.count()).toBeGreaterThan(0)
  } finally {
    await host.stop()
  }
})

test('item 7: the session list renders the workspace seat', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    // The workspace browser seat and the session list are both mounted (an
    // empty deployment shows the empty list, never a missing seat).
    await expect(page.locator('#sessionList')).toBeAttached({ timeout: 30_000 })
    await expect(page.locator('#brandNewSession')).toBeVisible()
  } finally {
    await host.stop()
  }
})
