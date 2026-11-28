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
