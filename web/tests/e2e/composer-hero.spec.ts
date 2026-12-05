/**
 * LEDGER D15/D35/D36/D41 through a real browser: the empty-conversation hero.
 *
 * Before this case, a fresh session showed a bare white column (the hero group
 * was skipped because the config records counted as "events"), the composer
 * input shrank to ~20ch with a UA border (the native `<input>` kept its
 * default width, unlike dsh's contenteditable div), the toolbar row had no
 * flex layout (silent line-wrapping), and the hero chrome floated at the top
 * while the card pinned to the bottom (split by the whole viewport).
 *
 * The assertions are geometric on purpose: these are layout defects no unit
 * test can see. Each one flips independently — pre-fix they were all red.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

test('new session: hero group renders, composer fills the card, toolbar is one row', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#composerInput')).toBeVisible({ timeout: 30_000 })

    // D41: a fresh New Session lands in hero phase with the hero group present
    // (headline + workspace row + card), not a bare white column. The initial
    // selection may be a prior session (active), so the New Session control is
    // the real pre-state for a blank session.
    await page.locator('#brandNewSession').click()
    await expect(page.locator('#convRoot')).toHaveAttribute('data-phase', 'hero', { timeout: 30_000 })
    await expect(page.locator('[data-hero]')).toBeVisible({ timeout: 15_000 })
    await expect(page.locator('[data-hero-workspace-row]')).toBeVisible()
    await expect(page.locator('.headline')).toContainText('Into the Unknown')

    // D15: the draft input spans the card's inner column (the native input's
    // UA `width:20ch` and 2px border must be reset). Allow the card's
    // horizontal padding as slack on each side.
    const card = await page.locator('#inputCard').boundingBox()
    const input = await page.locator('#composerInput').boundingBox()
    expect(card).not.toBeNull()
    expect(input).not.toBeNull()
    expect(input!.width).toBeGreaterThan(card!.width - 20)
    const inputStyle = await page.locator('#composerInput').evaluate((el) => {
      const cs = getComputedStyle(el)
      return { borderTop: cs.borderTopWidth, display: cs.display }
    })
    expect(inputStyle.borderTop).toBe('0px')
    expect(inputStyle.display).toBe('block')

    // D36: the toolbar row (attach + chips + send) lays out on a single line —
    // the row height stays well under two lines' worth of controls.
    const row = page.locator('#inputCard .row')
    await expect(row).toBeVisible()
    const rowBox = await row.boundingBox()
    expect(rowBox).not.toBeNull()
    expect(rowBox!.height).toBeLessThan(48)

    // D35: the hero chrome and the composer card are one centred stack — the
    // vertical gap between the workspace row and the card is the composer's
    // 8px rhythm, not most of the viewport (pre-fix it was ~347px at 900h).
    const headline = await page.locator('.headline').boundingBox()
    const workspaceRow = await page.locator('[data-hero-workspace-row]').boundingBox()
    expect(headline).not.toBeNull()
    expect(workspaceRow).not.toBeNull()
    expect(card).not.toBeNull()
    const stackGap = card!.y - (workspaceRow!.y + workspaceRow!.height)
    expect(stackGap).toBeLessThan(40)
    // And the whole stack is centred in the viewport, not pinned to either edge.
    const topMargin = headline!.y
    const bottomMargin = 900 - (card!.y + card!.height)
    expect(topMargin).toBeGreaterThan(120)
    expect(bottomMargin).toBeGreaterThan(120)
    expect(Math.abs(topMargin - bottomMargin)).toBeLessThan(160)
  } finally {
    await host.stop()
  }
})