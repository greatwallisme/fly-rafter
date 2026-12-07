/**
 * The boot smoke: a real host, a real Chromium, the token-to-shell chain.
 *
 * This is the gate's own self-check — if it fails, every other case would fail
 * for the same reason, so it asserts the smallest end-to-end truth first.
 */

import { expect, test } from '@playwright/test'
import { bootWebHost, exchangeToken } from './fixtures/host'

test('the host boots, the token authenticates, and the shell mounts', async ({ page }) => {
  const host = await bootWebHost()
  try {
    // The URL line carries the launch token (appendix §9.4).
    expect(host.authenticatedUrl).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/\?token=.+$/)
    const exchange = await exchangeToken(host.origin, host.token)
    expect(exchange.status).toBe(303)
    expect(exchange.cookie).toMatch(/^fr-auth-/)
    expect(exchange.location).toBe('./')

    // Entering through the printed URL lands on the mounted shell: the token
    // exchange sets the cookie and the redirect serves the real dist.
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#root')).toBeAttached()
    // The shell renders client-side; wait for an element the App always mounts
    // rather than a spinner state.
    await expect(page.locator('body')).toContainText(/Fly Rafter/i, { timeout: 30_000 })
  } finally {
    await host.stop()
  }
})

test('the sidebar collapse rail toggles and hides wide-only content (A10)', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    // Dismiss the first-run overlays (they make the app root inert): the
    // preview-version notice then the get-started dialog.
    const root = page.locator('#sidebarRoot')
    await expect(root).toBeVisible({ timeout: 30_000 })
    const welcome = page.getByRole('button', { name: '继续' })
    if (await welcome.isVisible().catch(() => false)) await welcome.click()
    const getStarted = page.getByRole('button', { name: '关闭' })
    if (await getStarted.isVisible().catch(() => false)) await getStarted.click()
    // Expanded by default: no collapsed class, the brand wordmark renders.
    await expect(root).not.toHaveClass(/collapsed/)
    await expect(page.locator('#brandNewSession')).toBeVisible()
    // The toggle collapses the rail: the collapsed class lands and the
    // wide-only brand button unmounts.
    await page.locator('#sidebarToggle').click()
    await expect(root).toHaveClass(/collapsed/, { timeout: 5_000 })
    await expect(page.locator('#brandNewSession')).toHaveCount(0)
    // The frame track narrows to the 56px rail.
    await expect(page.locator('#frame')).toHaveAttribute('style', /grid-template-columns:[^;]*56px/)
    // Toggling again re-expands.
    await page.locator('#sidebarToggle').click()
    await expect(root).not.toHaveClass(/collapsed/, { timeout: 5_000 })
    await expect(page.locator('#brandNewSession')).toBeVisible()
  } finally {
    await host.stop()
  }
})
