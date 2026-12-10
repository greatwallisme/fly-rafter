/**
 * A `read` tool call through a real browser: the keyed read card renders the
 * file's real content as a line-numbered `ReadBlock` — the persisted `meta`
 * (path/offset/lines/totalLines) plus the envelope-stripped body — then expands
 * the body. This covers a tool card the map still lists as uncovered, and it
 * asserts the resolved file content (README's own first line), not that a node
 * exists: an existence check would pass on an empty card.
 *
 * The scripted provider emits a `tool_use` block naming `read` with
 * `file_path: "README.md"` (the host's cwd is the repo root), then the closing
 * answer. A read is a non-escalating fs tool, so it settles under the web
 * default preset and exercises the real dispatch → meta → read-card path.
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost } from './fixtures/turn'
import { READ_USE_SSE, TOOL_ANSWER_SSE } from './fixtures/provider'

test('read card: a read tool call renders the file content as a line-numbered block', async ({ page }) => {
  const { host, provider } = await bootTurnHost({ turnSses: [READ_USE_SSE, TOOL_ANSWER_SSE] })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await page.locator('#composerInput').fill('read the readme')
    await page.locator('#sendBtn').click()

    const scroll = page.locator('#convScroll')
    // The round's own answer is the stable signal both turns settled; open the
    // turn-process fold so the tool card is in view (it folds on turn end).
    await expect(scroll).toContainText('tool round complete', { timeout: 90_000 })
    const control = scroll.locator('.turnProcessControl')
    if (await control.count()) await control.first().click()

    // The real read row (`data-tool="read"`) carries the localized title and the
    // path summary. It settles `ok` (a read of a readable file does not fail).
    const row = scroll.locator('[data-tool="read"]')
    await expect(row.first()).toBeVisible({ timeout: 30_000 })
    await expect(row.first()).toHaveAttribute('data-state', 'ok')
    await expect(row.first()).toContainText('读取')

    // Expanding the row opens the read body: a `ReadBlock` card whose banner is
    // the file path and whose line-numbered content is the real file text. The
    // resolved content (README's first heading) proves the card is not empty.
    await row.first().click()
    const block = row.first().locator('[data-read]')
    await expect(block).toBeVisible({ timeout: 15_000 })
    await expect(block.locator('[data-code-block-banner]')).toContainText('README.md')
    await expect(block).toContainText('Fly Rafter')
  } finally {
    await host.stop()
    await provider.stop()
  }
})