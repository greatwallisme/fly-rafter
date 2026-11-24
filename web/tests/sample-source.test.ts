import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const repo = fileURLToPath(new URL('../../', import.meta.url))
const read = (p: string): string => readFileSync(new URL(p, `file://${repo}`), 'utf8')

/** The six verbatim token stylesheets (sample-page judgement, appendix v3 §10). */
const TOKEN_SHEETS = [
  'tokens.css',
  'dsh-base.css',
  'dsh-elevation-font.css',
  'dsh-scrollbar.css',
  'dsh-corner-shape.css',
  'dsh-focus.css',
] as const

describe('sample-source contract (REQ-FR-WEB-FRONTEND-2)', () => {
  it('copies_the_six_token_sheets_byte_for_byte_from_the_sample_page', () => {
    for (const name of TOKEN_SHEETS) {
      const sample = read(`doc/appendix-web-sample/${name}`)
      const copy = read(`web/src/styles/${name}`)
      expect(copy, `${name} must be a byte-for-byte sample copy`).toBe(sample)
    }
  })

  it('keeps_theme_css_shell_role_and_the_entry_mount_shape', () => {
    // theme.css ships the shell duties (html/body heights, font stack, dark switch).
    const theme = read('web/src/styles/theme.css')
    expect(theme).toContain('html')
    expect(theme).toContain('body')
    const main = read('web/src/main.tsx')
    expect(main).toContain("getElementById('root')")
    expect(main).toContain('createRoot')
    // Every token sheet is imported by the entry, in sample order.
    for (const name of TOKEN_SHEETS) {
      expect(main).toContain(`./styles/${name}`)
    }
    const html = read('web/index.html')
    expect(html).toContain('<div id="root"></div>')
    expect(html).toContain('/src/main.tsx')
  })
})

describe('dsh baseline contract (REQ-FR-WEB-FRONTEND-1)', () => {
  it('carries_the_dsh_version_baseline_and_vite_shape', () => {
    const pkg: {
      devDependencies: Record<string, string>
      scripts: Record<string, string>
      type: string
    } = JSON.parse(read('web/package.json'))
    expect(pkg.type).toBe('module')
    expect(pkg.scripts.build).toBe('vite build')
    expect(pkg.scripts.test).toBe('vitest run')
    expect(pkg.scripts.typecheck).toBe('tsc --noEmit')
    const deps = pkg.devDependencies
    expect(deps.react).toBe('^18.2.0')
    expect(deps['react-dom']).toBe('^18.2.0')
    expect(deps.vite).toBe('^6.4.3')
    expect(deps.vitest).toBe('^4.1.11')
    expect(deps.typescript).toBe('^6.0.3')
    expect(deps['@vitejs/plugin-react']).toBe('^4.7.0')
    const vite = read('web/vite.config.ts')
    expect(vite).toContain("base: './'")
    expect(vite).toContain("target: 'es2022'")
    expect(vite).toContain("dedupe: ['react', 'react-dom']")
  })
})
