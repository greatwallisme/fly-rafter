/**
 * LEDGER interrupted-turn / live-interactions (cancel arm) through a real
 * browser: a turn that is live (the provider holds the stream open), the
 * running composer's cancel control, and the stopped state the timeline folds
 * after the cancellation lands.
 *
 * A green test must prove the cancel actually stopped the live turn — the
 * control disappears, the tail reads 已停止, and no answer ever arrives. An
 * existence check on the cancel button would pass whether or not stopping
 * works.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'
import { startMockProvider } from './fixtures/provider'

test('interrupted turn: cancelling a live turn stops it and folds a stopped tail', async ({ page }) => {
  // The provider never settles this turn: the only way it ends is the cancel.
  const provider = await startMockProvider({ holdRequests: true })
  const host = await bootWebHost({
    env: { DEEPSEEK_API_KEY: 'e2e-key', DEEPSEEK_BASE_URL: provider.baseUrl },
  })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('a turn I will cancel')
    await page.locator('#sendBtn').click()

    // The turn is live: the composer swaps send for the cancel control and the
    // provider is genuinely holding the conversation turn's stream open. The
    // held count (not the total request count — the title request never
    // counts) is the causal "the turn reached the model" gate: cancelling
    // before it would race the turn's own start.
    const cancel = page.getByRole('button', { name: '取消' })
    await expect(cancel).toBeVisible({ timeout: 30_000 })
    await expect.poll(() => provider.heldTurnCount(), { timeout: 30_000 }).toBe(1)

    // Cancel: the control disappears (the turn is no longer running).
    await cancel.click()
    await expect(cancel).toBeHidden({ timeout: 30_000 })
    await expect(page.locator('#sendBtn')).toBeVisible({ timeout: 30_000 })

    // The tail folds a stopped process disclosure — the cancellation recorded
    // a stopped turn, not a settled one. No answer text ever streams in.
    const tail = page.locator('#convScroll .turnProcessControl').last()
    await expect(tail).toContainText('已停止', { timeout: 30_000 })
    await expect(page.locator('#convScroll')).not.toContainText('mocked answer', { timeout: 5_000 })

        // The provider counted exactly the one held turn.
    expect(provider.turnCount()).toBe(1)
  } finally {
    // The end reason lives in the durable log the host deletes with its home;
    // its stderr diagnostics are the on-the-spot evidence for a wrong tail.
    test.info().attach('host-stderr', { body: host.stderr() || '<empty>', contentType: 'text/plain' })
    await host.stop()
    await provider.stop()
  }
})