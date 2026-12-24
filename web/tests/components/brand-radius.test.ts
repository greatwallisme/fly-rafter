/** Web brand-mark and radius contract (Phase 1).
 *
 * The brand mark must come from the single repository asset `assets/fr.svg`
 * (never a duplicated inline path), and the rendered UI keeps the user's
 * tiny 2px non-circular chrome radius while circular indicators stay circles.
 * The six dsh token sheets stay verbatim; the fr-owned brand.css sheet loaded
 * last carries the override, so these guards check the wiring at each layer.
 */

import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs'
import { join } from 'node:path'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { BrandMark } from '../../src/components/BrandMark.tsx'

const WEB_ROOT = join(import.meta.dirname, '..', '..')
const REPO_ROOT = join(WEB_ROOT, '..')
const SRC_ROOT = join(WEB_ROOT, 'src')
const RADIUS_TOKENS = ['xs', 'sm', 'md', 'lg', 'xl', 'panel'] as const
const RADIUS_DECLARATION = /\b(?:border(?:-(?:(?:top|bottom)-(?:left|right)|(?:start|end)-(?:start|end)))?-radius)\s*:\s*([^;{}]+)(?:;|(?=\s*\}))/gu
const CUSTOM_RADIUS = /(--[\w-]*radius[\w-]*)\s*:\s*([^;{}]+)(?:;|(?=\s*\}))/gu
const CIRCLE_RULE = /\{[^{}]*border-radius\s*:\s*50%[^{}]*\}/gu
/** Pinned dsh token sheet whose scrollbar capsule is overridden in brand.css. */
const PINNED_SCROLLBAR = join(SRC_ROOT, 'styles', 'dsh-scrollbar.css')

function walkFiles(dir: string, suffix: string): string[] {
  const files: string[] = []
  for (const name of readdirSync(dir)) {
    const path = join(dir, name)
    if (statSync(path).isDirectory()) files.push(...walkFiles(path, suffix))
    else if (name.endsWith(suffix)) files.push(path)
  }
  return files
}

function pxSizes(value: string): number[] {
  return [...value.matchAll(/(\d+(?:\.\d+)?)px/gu)].map((match) => Number(match[1]))
}

/** Resolve the radius custom properties used by the component sheets. */
function resolveRadiusValue(value: string, custom: ReadonlyMap<string, string>, depth = 0): string {
  if (depth > 8) return value
  return value.replace(/var\(\s*(--[\w-]+)\s*(?:,\s*([^()]*))?\)/gu, (_match, name: string, fallback: string | undefined) => {
    if (name.startsWith('--dsw-radius-')) return '2px'
    const raw = custom.get(name)
    if (raw !== undefined) return resolveRadiusValue(raw, custom, depth + 1)
    if (fallback !== undefined) return fallback.trim()
    return `var(${name})`
  })
}

describe('BrandMark uses the repository assets/fr.svg asset', () => {
  it('renders the shared mark as a currentColor mask target at the artwork aspect ratio', () => {
    const html = renderToStaticMarkup(createElement(BrandMark, { size: 26 }))
    expect(html).toContain('class="brandLogo"')
    expect(html).toContain('data-brand-logo="fr-svg"')
    expect(html).toContain('aria-hidden="true"')
    expect(html).toContain('height:26px')
    const width = Number(/width:([0-9.]+)px/u.exec(html)?.[1])
    expect(width).toBeGreaterThan(26)
  })

  it('points the mask at assets/fr.svg, crops its padding, and inherits the theme ink', () => {
    expect(existsSync(join(REPO_ROOT, 'assets', 'fr.svg'))).toBe(true)
    const css = readFileSync(join(SRC_ROOT, 'styles', 'brand.css'), 'utf8')
    expect(css).toContain("url('../../../assets/fr.svg')")
    expect(css).toContain('background-color: currentColor')
    expect(css).toContain('124.21875% 170.053476%')
    expect(css).toContain('mask: url(')
    expect(css).toContain('-webkit-mask: url(')
  })

  it('imports brand.css last so its radius override and mark styles win', () => {
    const main = readFileSync(join(SRC_ROOT, 'main.tsx'), 'utf8')
    const brandAt = main.indexOf("import './styles/brand.css'")
    expect(brandAt).toBeGreaterThan(-1)
    expect(brandAt).toBeGreaterThan(main.indexOf("import './styles/dsh-scrollbar.css'"))
    expect(brandAt).toBeGreaterThan(main.indexOf("import './styles/shell.css'"))
    expect(main).toContain("import './styles/tokens.css'")
  })

  it('leaves room for the out-of-root brand asset in the Vite dev server', () => {
    const vite = readFileSync(join(WEB_ROOT, 'vite.config.ts'), 'utf8')
    expect(vite).toMatch(/fs:\s*\{[^}]*allow\s*:\s*\[[^\]]*new URL\('\.\.\/assets', import\.meta\.url\)/u)
  })

  it('replaces the legacy inline brand paths in Sidebar and HeroShell', () => {
    const sidebar = readFileSync(join(SRC_ROOT, 'components', 'Sidebar.tsx'), 'utf8')
    const hero = readFileSync(join(SRC_ROOT, 'components', 'HeroShell.tsx'), 'utf8')
    expect(sidebar).toContain('<BrandMark size={24} />')
    expect(sidebar).not.toContain('M22.4 0.57')
    expect(hero).toContain('<BrandMark size={26} />')
    expect(hero).not.toContain('M22.4 0.57')
  })
})

describe('Tiny 2px border radius scale', () => {
  it('keeps the six pinned dsh token sheets verbatim and overrides the scale in brand.css', () => {
    const base = readFileSync(join(SRC_ROOT, 'styles', 'dsh-base.css'), 'utf8')
    // The pinned reference keeps the original dsh scale; the fr override lives
    // in the fr-owned sheet loaded last.
    expect(base).toContain('--dsw-radius-panel: 28px;')
    const brand = readFileSync(join(SRC_ROOT, 'styles', 'brand.css'), 'utf8')
    for (const token of RADIUS_TOKENS) {
      expect(brand).toMatch(new RegExp(`--dsw-radius-${token}:\\s*2px;`))
    }
    expect(brand).toMatch(/::-webkit-scrollbar-thumb\s*\{\s*border-radius:\s*2px;/u)
  })

  it('keeps every rendered non-circular CSS radius at most 2px', () => {
    const cssFiles = walkFiles(SRC_ROOT, '.css')
    const custom = new Map<string, string>()
    for (const file of cssFiles) {
      const css = readFileSync(file, 'utf8')
      for (const match of css.matchAll(CUSTOM_RADIUS)) {
        const name = match[1]
        if (name !== undefined && !name.startsWith('--dsw-radius-')) custom.set(name, match[2]?.trim() ?? '')
      }
    }
    const violations: string[] = []
    for (const file of cssFiles) {
      // Pinned sheet: its scrollbar thumb is overridden to 2px in brand.css.
      if (file === PINNED_SCROLLBAR) continue
      const css = readFileSync(file, 'utf8')
      for (const match of css.matchAll(RADIUS_DECLARATION)) {
        const raw = match[1]?.trim() ?? ''
        for (const fallback of raw.matchAll(/var\([^,)]+\s*,\s*([^)]+)\)/gu)) {
          if (pxSizes(fallback[1] ?? '').some((size) => size > 2)) violations.push(`${file}: fallback ${raw}`)
        }
        const value = resolveRadiusValue(raw, custom).trim()
        if (value === '50%' || value === 'inherit' || value === '0') continue
        if (value.includes('%') || value.includes('var(')) {
          violations.push(`${file}: unresolved ${raw}`)
          continue
        }
        if (pxSizes(value).some((size) => size > 2)) violations.push(`${file}: ${raw} -> ${value}`)
      }
    }
    expect(violations).toEqual([])
  })

  it('keeps inline TSX/TS radius literals within the same 2px policy', () => {
    const violations: string[] = []
    for (const suffix of ['.ts', '.tsx']) {
      for (const file of walkFiles(SRC_ROOT, suffix)) {
        const source = readFileSync(file, 'utf8')
        for (const match of source.matchAll(/['"]?borderRadius['"]?\s*:\s*(['"]?)([^,}\n]+)\1/gu)) {
          const value = match[2]?.trim() ?? ''
          if (value.includes('50%') || value.includes('var(')) continue
          const sizes = [...value.matchAll(/(\d+(?:\.\d+)?)(?:px)?/gu)].map((size) => Number(size[1]))
          if (sizes.some((size) => size > 2)) violations.push(`${file}: borderRadius ${value}`)
        }
      }
    }
    expect(violations).toEqual([])
  })

  it('keeps every circular 50% indicator on the round corner shape', () => {
    const violations: string[] = []
    let circles = 0
    for (const file of walkFiles(SRC_ROOT, '.css')) {
      const css = readFileSync(file, 'utf8')
      for (const match of css.matchAll(CIRCLE_RULE)) {
        circles += 1
        if (!/corner-shape\s*:\s*round/u.test(match[0])) violations.push(file)
      }
    }
    expect(circles).toBeGreaterThan(15)
    expect(violations).toEqual([])
  })
})
