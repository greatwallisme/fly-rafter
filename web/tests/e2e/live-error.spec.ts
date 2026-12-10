/**
 * LEDGER live-interactions (error arm) through a real browser: a provider
 * failure surfaces as a failed turn — the tail reads 处理失败, the timeline
 * draws the error row with the provider's own message, and the composer
 * recovers so the user can retry.
 *
 * A green test must prove the failure is honest end to end: no fabricated
 * answer text, the provider's message visible, and the lane still usable after
 * the failure.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { startMockProvider } from './fixtures/provider'

test('live error: a provider failure ends the turn failed with its message, and the lane recovers', async ({ page }) => {
  // A 400 invalid-request maps to a NON-retryable code, so the turn settles
  // into its failure without the 5-attempt retry ladder a 500 would ride
  // (dsh's retryable family: SERVER/RATE_LIMIT/TIMEOUT/TRANSPORT/EMPTY).
  const provider = await startMockProvider({ failTurnStatus: 400 })
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('a turn that will fail')
    await page.locator('#sendBtn').click()

    // The settled tail reads the failed state (not stopped, not completed).
    const tail = page.locator('#convScroll .turnProcessControl').last()
    await expect(tail).toContainText('处理失败', { timeout: 60_000 })

    // The error row carries the provider's own message — honest failure
    // surface, not a generic spinner.
    const errorRow = page.locator('#convScroll .turnErrorRow').last()
    await expect(errorRow).toBeVisible({ timeout: 30_000 })
    await expect(errorRow).toContainText('provider exploded')

    // No fabricated answer ever streams in.
    await expect(page.locator('#convScroll')).not.toContainText('mocked answer', { timeout: 5_000 })

    // The lane recovered: the consumed draft cleared (the placeholder shows
    // again), so typing re-arms the send button — the user can retry a turn
    // after the failure.
    await expect(page.locator('#composerPlaceholder')).toBeVisible({ timeout: 15_000 })
    await page.locator('#composerInput').fill('retry after failure')
    await expect(page.locator('#sendBtn')).toBeEnabled({ timeout: 15_000 })
  } finally {
    await host.stop()
    await provider.stop()
  }
})