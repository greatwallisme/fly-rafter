/**
 * LEDGER file-upload-round through a real browser: choosing a file through the
 * composer's hidden attachment input raises an attachment rail card, and the
 * card's remove control clears the rail.
 *
 * The upload RPC reaches the real host (`session.attachment` → attachments
 * store), so a green test proves the intake path wires an actual draft into the
 * rail — not that a hidden input exists. The remove control then clears it,
 * proving the rail reflects live draft state.
 */

import { expect, test } from './fixtures/shell'
import { bootTurnHost } from './fixtures/turn'

test('file upload: choosing a file raises a rail card and remove clears it', async ({ page }) => {
  const { host, provider } = await bootTurnHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#composerInput')).toHaveAttribute('contenteditable', 'true')

    const rail = page.locator('#attRail')
    await expect(rail).toHaveCount(0)

    // Feed a real PNG through the composer's own hidden input (the same control
    // its paperclip opens): a 1x1 transparent PNG.
    const png = Buffer.from(
      'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
      'base64',
    )
    await page.locator('input[data-attachment-input]').setInputFiles({
      name: 'probe.png',
      mimeType: 'image/png',
      buffer: png,
    })

    // The rail appears with a thumbnail for the chosen image (the image draft
    // path). The preview/remove controls are keyed by file name.
    await expect(rail).toBeVisible({ timeout: 30_000 })
    await expect(rail.locator('button[aria-label="预览 probe.png"]')).toHaveCount(1, { timeout: 15_000 })
    await expect(rail.locator('img')).toHaveAttribute('alt', 'probe.png')

    // Removing the draft clears the rail (empty rail renders nothing).
    await rail.locator('button[aria-label="移除 probe.png"]').click()
    await expect(page.locator('#attRail')).toHaveCount(0, { timeout: 15_000 })
  } finally {
    await host.stop()
    await provider.stop()
  }
})