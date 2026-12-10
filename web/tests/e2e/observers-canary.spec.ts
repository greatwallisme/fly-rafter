/**
 * The failure-floor canary: prove the four-observer floor still bites real
 * breakage after capture-time sealing was added.
 *
 * The shell fixture now seals its observers at `host.stop()` so the deliberate
 * server teardown (client reconnect ladder + in-flight RPC racing the retired
 * gateway) is not charged to the product. That sealing must NOT defang the
 * floor: a genuine console error or page error emitted while the server is up
 * has to be recorded and still red the case. This canary drives both halves
 * against a real host so the seal can never silently swallow a real defect.
 *
 * It runs on plain `@playwright/test` (not the shell fixture) because it
 * intentionally produces one console error and asserts the floor reacts; the
 * shell fixture's automatic floor would otherwise fail the canary itself.
 */

import { expect, test } from '@playwright/test'
import { bootWebHost } from './fixtures/host'
import { expectNoFailures, observeFailures, sealObservers } from './fixtures/observers'

test('failure floor canary: pre-seal breakage reds the floor, post-seal teardown noise does not', async ({ page }) => {
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })

    const obs = observeFailures(page)

    // A genuine console error while the server is up is exactly the class the
    // floor exists to catch: it must be recorded and red the case.
    await page.evaluate(() => {
      console.error('canary genuine console error before teardown')
    })
    await expect
      .poll(() => obs.consoleProblems.some((message) => message.includes('canary genuine console error')))
      .toBe(true)
    expect(() => expectNoFailures(obs)).toThrow()

    // Sealing is what `host.stop()` does. After the seal, the same class of
    // console error is teardown collateral and must be dropped, not recorded.
    sealObservers()
    await page.evaluate(() => {
      console.error('canary teardown collateral after seal')
    })
    await page.waitForTimeout(100)
    expect(obs.consoleProblems.some((message) => message.includes('canary teardown collateral'))).toBe(false)

    // The genuine pre-seal error is still the only problem the floor sees.
    expect(obs.consoleProblems).toContainEqual('[error] canary genuine console error before teardown')
  } finally {
    await host.stop()
  }
})