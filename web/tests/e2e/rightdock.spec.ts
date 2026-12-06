/**
 * The right dock's tab families through a real browser (LEDGER I: I3 start
 * page, I4 chrome, I5 files tree, I8 document preview, I2 split). The dockkit
 * engine and the bodies' pure decisions are covered in vitest; this proves the
 * wiring only a browser sees: opening the column, the start page's doors,
 * listing the session's real workspace tree, opening a file into a document tab,
 * splitting into a second pane, and collapsing the column.
 */

import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

test('right dock: start page doors, files tree, document tab, split, collapse', async ({ page }) => {
  // A wide viewport so the dock has room for two working halves (the kit's
  // room rule blocks a split below ~2× the strip's fixed width).
  await page.setViewportSize({ width: 1800, height: 900 })
  const host = await bootWebHost()
  try {
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#composerInput')).toBeVisible()

    // Open a fresh session so the dock has a workspace root (its cwd). The
    // attachment add-button only renders once the composer carries a real
    // sessionId (`attachmentSeat` is undefined on the hero), so it — not the
    // always-present send button — is the observable that the selection
    // landed (the race the dock-from-fresh-session flake bit on).
    await page.locator('#brandNewSession').click()
    await expect(page.locator('button.add')).toBeVisible({ timeout: 30_000 })

    // Open the column: the header corner control toggles it open onto the
    // start page.
    await page.getByRole('button', { name: '打开右侧栏' }).click()
    const dock = page.locator('#rightDock')
    await expect(dock).toBeVisible({ timeout: 30_000 })
    await expect(dock.locator('[data-right-dock-guide]')).toBeVisible()

    // D44: a lone docked guide is the column's home page, not a closable tab.
    // dsh withholds its close route (a sole docked guide), which the kit draws
    // as a quiet chip: no capsule background, no close control. The walkthrough
    // showed a grey capsule + an X; the start tab must not be closable.
    const guideTab = dock.locator('[data-dockkit-tab]').first()
    await expect(guideTab).toHaveAttribute('data-dockkit-tab-quiet', 'true')
    await expect(guideTab.locator('[data-dockkit-tab-close]')).toHaveCount(0)

    // The files door opens the workspace tree in place (the guide tab is
    // replaced), listing the session's real cwd.
    await dock.locator('[data-right-dock-guide-entry="files"]').click()
    const files = dock.locator('[data-right-dock-files]')
    await expect(files).toBeVisible({ timeout: 30_000 })
    // The workspace root is never empty (the repo itself): a real entry row
    // must appear, and there is always at least one regular file in it.
    await expect(files.locator('[data-files-entry]').first()).toBeVisible({ timeout: 30_000 })
    const firstFile = files.locator('[data-files-entry="file"]').first()
    await expect(firstFile).toBeVisible({ timeout: 30_000 })

    // D46: expanding a directory indents its children one 18px step, so the
    // tree reads as a hierarchy (dsh `FilesBody.module.css .level .level`).
    // The walkthrough showed children flush with the root.
    const rootRow = files.locator('[data-files-entry="directory"] .rdFilesRow', { hasText: 'crates' })
    await expect(rootRow).toBeVisible({ timeout: 30_000 })
    const rootIconX = (await rootRow.boundingBox())!.x
    await rootRow.click()
    const nestedRow = files.locator('[data-files-entry="directory"] .rdFilesList .rdFilesRow').first()
    await expect(nestedRow).toBeVisible({ timeout: 30_000 })
    const childIconX = (await nestedRow.boundingBox())!.x
    expect(childIconX).toBeGreaterThanOrEqual(rootIconX + 12)

    // Open that file into a document tab: the header names it and the body
    // resolves a real arm (a text page for a source file).
    const fileName = (await firstFile.locator('.rdFilesName').innerText()).trim()
    await firstFile.locator('.rdFilesRow').click()
    const doc = dock.locator('[data-right-dock-document]')
    await expect(doc).toBeVisible({ timeout: 30_000 })
    await expect(doc.locator('.rdDocHeader')).toHaveText(fileName)
    await expect(doc.locator('[data-doc-arm]').first()).toBeVisible({ timeout: 30_000 })

    // Split the dock into a second pane. The dock column is ~0.45fr, too narrow
    // for two working halves (the kit's room rule disables the control with the
    // "width" block); fullscreen widens it to the whole viewport so the split
    // becomes available, then clicking it yields a second empty pane.
    await expect(dock.locator('[data-dockkit-split-button]').first()).toBeDisabled()
    await dock.locator('[data-right-dock-mode="fullscreen"]').click()
    await expect(dock).toHaveAttribute('data-dock-mode', 'fullscreen')
    // D52: fullscreen is exactly the viewport — the bordered panel must not
    // bleed past the frame by its 0.5px divider (box-sizing: border-box).
    const viewport = page.viewportSize()
    const fsBox = await dock.boundingBox()
    expect(fsBox).not.toBeNull()
    expect(Math.round(fsBox!.x)).toBe(0)
    expect(Math.round(fsBox!.width)).toBe(viewport!.width)
    const splitButton = dock.locator('[data-dockkit-split-button]').first()
    await expect(splitButton).toBeEnabled({ timeout: 15_000 })
    await splitButton.click()
    // Two panes now: the surface draws one tab strip per docked pane.
    await expect(dock.locator('[data-dockkit-strip]')).toHaveCount(2, { timeout: 15_000 })

    // Back to push mode: the bordered panel sits flush against the centre
    // column instead of overlapping it by its 0.5px divider (D52).
    await dock.locator('[data-right-dock-mode="push"]').click()
    await expect(dock).toHaveAttribute('data-dock-mode', 'push')
    const centreBox = await page.locator('.centerCol').boundingBox()
    const pushBox = await dock.boundingBox()
    expect(centreBox).not.toBeNull()
    expect(pushBox).not.toBeNull()
    const centreRight = centreBox!.x + centreBox!.width
    // Flush: the dock's left edge meets the centre's right edge (no overlap
    // beyond the 1px antialias allowance).
    expect(pushBox!.x).toBeGreaterThanOrEqual(centreRight - 1)
    expect(pushBox!.x).toBeLessThanOrEqual(centreRight + 1)

    // Collapse the column from its chrome; the header reopen control returns.
    await dock.locator('[data-right-dock-toggle]').click()
    await expect(dock).toBeHidden()
    await expect(page.getByRole('button', { name: '打开右侧栏' })).toBeVisible()
  } finally {
    await host.stop()
  }
})
