/**
 * LEDGER markdown-inline-code-links / clickable-links-gallery (URL safety arm)
 * through a real browser: inline code renders as code, a plain URL renders as
 * an anchor with a resolved href, and a `javascript:` destination never
 * becomes clickable.
 *
 * The scripted answer carries all three shapes; each assertion names the
 * user-visible fact it fails on. The unsafe-scheme claim is the security arm
 * of dsh's link gallery — a regression that renders `javascript:` clickable
 * turns this red.
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost, sendPrompt } from './fixtures/turn'
import { turnSseOf } from './fixtures/provider'

test('markdown links: code stays code, URLs anchor, and javascript: never clicks', async ({ page }) => {
  const answer = [
    'Use `npm run build` locally.',
    '',
    'Docs at https://example.com/guide.',
    '',
    'Never [click](javascript:alert(1)).',
  ].join('\n')
  const { host, provider } = await bootTurnHost({ sse: turnSseOf(answer) })
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')
    await sendPrompt(page, 'render link shapes', 'click')

    const body = page.locator('#convScroll .assistantBody').last()
    // Inline code stays a code element with the verbatim token.
    await expect(body.locator('code')).toHaveText('npm run build')
    // The plain URL autolinked to a real anchor with its destination.
    const link = body.locator('a[href="https://example.com/guide"]')
    await expect(link).toHaveCount(1)
    // The javascript: scheme never survives into an anchor href (the XSS
    // guard strips or neutralizes it).
    const dangerous = body.locator('a[href^="javascript"]')
    await expect(dangerous).toHaveCount(0)
    await expect(body).toContainText('click')
  } finally {
    await host.stop()
    await provider.stop()
  }
})