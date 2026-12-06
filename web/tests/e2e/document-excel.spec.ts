/**
 * The right dock's spreadsheet arm through a real browser (LEDGER I8). This is
 * the D61 regression: fr ported `@fortune-sheet/{react,core}` for the Excel
 * preview but did not carry dsh's read-only pnpm patches for them, so the
 * unpatched `InputBox` layout effect re-entered `setContext` on every read-only
 * render and tripped React error #185 — the preview unmounted and the grid area
 * stayed blank (the walkthrough's "name box / fx / sheet tab render, no cells").
 * A separate height bug (`.rdDoc` sized by `flex: 1` inside a `display: block`
 * `tabBody`) collapsed the workbook to its header band.
 *
 * The assertion is the user-visible outcome, not element existence: opening a
 * workbook paints real cell glyphs into the grid canvas. An element-existence
 * check ("`[data-excel-preview]` is attached") passed on the broken build — the
 * component mounted, then threw. An opaque-pixel check is nearly as weak: the
 * grid area is filled white unconditionally, so it passes on an empty grid.
 * Dark-glyph pixels are the discriminator, and the shell fixture's failure
 * floor catches the thrown React error directly.
 */

import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import ExcelJS from 'exceljs'
import { expect, test } from './fixtures/shell'
import { bootWebHost } from './fixtures/host'

/** Writes a small, realistic workbook (a `<sheetFormatPr>` row height like Excel emits). */
async function writeWorkbook(dir: string): Promise<void> {
  const workbook = new ExcelJS.Workbook()
  const sheet = workbook.addWorksheet('季度报表')
  sheet.addRow(['季度', '收入', '增长'])
  sheet.addRow(['Q1', 100, '10%'])
  sheet.addRow(['Q2', 200, '20%'])
  await workbook.xlsx.writeFile(join(dir, '季度报表.xlsx'))
}

test('right dock: an opened workbook paints its grid (D61)', async ({ page }) => {
  const workspace = mkdtempSync(join(tmpdir(), 'fr-excel-e2e-'))
  await writeWorkbook(workspace)
  // The host's cwd is the new session's default workspace root, so the temp
  // directory (holding the workbook) is what the files tree lists.
  let host: Awaited<ReturnType<typeof bootWebHost>> | undefined
  try {
    host = await bootWebHost({ cwd: workspace })
    await page.setViewportSize({ width: 1440, height: 900 })
    await page.goto(host.authenticatedUrl)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
    await expect(page.locator('#composerInput')).toBeVisible()

    // A fresh session (the dock needs a workspace root), then open the column.
    await page.locator('#brandNewSession').click()
    await expect(page.locator('button.add')).toBeVisible({ timeout: 30_000 })
    await page.getByRole('button', { name: '打开右侧栏' }).click()
    const dock = page.locator('#rightDock')
    await expect(dock).toBeVisible({ timeout: 30_000 })

    // Files door → the workbook appears in the session's real root.
    await dock.locator('[data-right-dock-guide-entry="files"]').click()
    const files = dock.locator('[data-right-dock-files]')
    await expect(files).toBeVisible({ timeout: 30_000 })
    const workbook = files.locator('.rdFilesName', { hasText: '季度报表.xlsx' })
    await expect(workbook).toBeVisible({ timeout: 30_000 })
    await workbook.click()

    // The document tab resolves the Excel arm and parses the bytes.
    const doc = dock.locator('[data-right-dock-document]')
    await expect(doc).toBeVisible({ timeout: 30_000 })
    const preview = doc.locator('[data-excel-preview]')
    await expect(preview).toBeVisible({ timeout: 30_000 })

    // The grid actually paints its data: a band over the first data row (just
    // under the ~20px column header) must carry dark glyph pixels. Opaque
    // pixels alone are NOT enough — FortuneSheet unconditionally fills the cell
    // area white before drawing cells, so an empty grid still paints an opaque
    // band. Only the rendered `Q1`/text glyphs produce dark pixels, so this is
    // the assertion that separates "cells rendered" from "blank grid painted".
    // On the D61 build the preview had unmounted (React #185) or collapsed to
    // its header band, so no dark glyphs appeared in the cell area at all.
    await expect.poll(async () => {
      return preview.evaluate((section) => {
        const canvas = section.querySelector('canvas')
        if (canvas === null) return -1
        const context = canvas.getContext('2d')
        if (context === null) return -1
        // The first data row sits just below the column header (~20px).
        const y = Math.min(30, canvas.height - 1)
        const width = Math.min(canvas.width, 220)
        const pixels = context.getImageData(0, y, width, 1).data
        let dark = 0
        for (let index = 0; index < pixels.length; index += 4) {
          if (pixels[index] < 140 && pixels[index + 1] < 140 && pixels[index + 2] < 140) dark += 1
        }
        return dark
      })
    }, { timeout: 20_000 }).toBeGreaterThan(10)
  } finally {
    await host?.stop()
    rmSync(workspace, { recursive: true, force: true })
  }
})
