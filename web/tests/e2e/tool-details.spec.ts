/**
 * LEDGER tool-details (bash) through a real browser: the keyed tool card for a
 * `bash` tool call renders its row (title + streamed command summary) and
 * expands to the input/output body.
 *
 * The scripted provider emits a `tool_use` block naming `bash` with the
 * `command` argument streamed as `partial_json`, then the closing answer. This
 * asserts the tool-card system end to end — wire call → ToolCallBlock → keyed
 * row → rendered card — not just that a node exists: the bash card carries the
 * real command text, and expanding reveals the body (an existence check on the
 * container would pass on an empty card).
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost } from './fixtures/turn'
import { TOOL_ANSWER_SSE, TOOL_USE_SSE } from './fixtures/provider'

test('tool details: a bash tool call renders its keyed card and expands to the command body', async ({ page }) => {
  const { host, provider } = await bootTurnHost({ turnSses: [TOOL_USE_SSE, TOOL_ANSWER_SSE] })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('run a shell command')
    await page.locator('#sendBtn').click()

    const scroll = page.locator('#convScroll')
    // The round's own answer is the stable signal both turns settled; open the
    // turn-process fold so the tool card is in view (process content folds on
    // turn end, the same race the skill-card case guards against).
    await expect(scroll).toContainText('tool round complete', { timeout: 90_000 })
    const control = scroll.locator('.turnProcessControl')
    if (await control.count()) await control.first().click()

    // The bash card is the real keyed row (`data-sample="bash"` under a button
    // role when expandable) with the localized title (运行命令) and the streamed
    // command summary.
    const card = scroll.locator('[data-sample="bash"]')
    await expect(card.first()).toBeVisible({ timeout: 30_000 })
    await expect(card.first()).toContainText('运行命令')

    // Expanding the row opens the body (a sibling of the data-sample root,
    // inside the outer `.toolCallCard`), where the real bash execution renders
    // its command/output. The card root is itself the button role when
    // expandable; click it to open the body.
    await card.first().click()
    await expect(card.first()).toHaveAttribute('aria-expanded', 'true')
    const toolCard = page.locator('.toolCallCard').filter({ has: page.locator('[data-sample="bash"]') }).first()
    await expect(toolCard).toContainText('E2E_TOOL_CARD', { timeout: 15_000 })
  } finally {
    await host.stop()
    await provider.stop()
  }
})