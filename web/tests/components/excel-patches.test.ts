/**
 * The three dependency patches the Excel preview needs are applied to
 * `node_modules` (the D61 root fix). dsh carries these as pnpm
 * `patchedDependencies`; fr uses npm, so they ride `patch-package` through the
 * `postinstall` hook. That hook is the only apply point and a skipped script
 * (`npm ci --ignore-scripts`, a stale `node_modules`) leaves the packages
 * pristine — silently restoring the read-only RegressSheet crash the walkthrough
 * logged as D61.
 *
 * This guard makes the apply step verified rather than assumed: it reads the
 * installed files and fails if a patch is missing, so the web gate cannot go
 * green on an unpatched install. It asserts the exact load-bearing lines, not a
 * hash, so it stays meaningful across dependency patch-version bumps.
 */

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

/** The `node_modules` root, resolved from this file's own location. */
const NODE_MODULES = join(import.meta.dirname, '..', '..', 'node_modules')

/** Reads one installed dependency file. */
function installed(relative: string): string {
  return readFileSync(join(NODE_MODULES, relative), 'utf8')
}

describe('excel preview dependency patches (D61)', () => {
  it('guards the read-only InputBox layout effect (react)', () => {
    // Without `&& context.forceFormulaRef`, the read-only branch re-enters
    // setContext every render and trips React error #185.
    const source = installed('@fortune-sheet/react/dist/index.esm.js')
    expect(source).toContain('!context.allowEdit && context.forceFormulaRef')
    // The read-only fx editor writes text, not parsed HTML.
    expect(source).toContain('refs.fxInput.current.textContent = value')
  })

  it('skips freeze-line drawing and adds read-only panning (core)', () => {
    const source = installed('@fortune-sheet/core/dist/index.esm.js')
    expect(source).toContain('if (this.sheetCtx.allowEdit === false) return;')
    expect(source).toContain('scrollbarX.scrollLeft += e.deltaX')
  })

  it('resolves workbook parts in browser builds (exceljs)', () => {
    // The `browser` field must point at the patched bundle, not the pristine
    // minified build Vite would otherwise bundle.
    const manifest = JSON.parse(installed('exceljs/package.json')) as { browser?: string }
    expect(manifest.browser).toBe('./dist/exceljs.js')
    expect(installed('exceljs/lib/xlsx/xform/book/workbook-xform.js'))
      .toContain('Missing worksheet relationship')
  })
})
