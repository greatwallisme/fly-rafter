import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { fileURLToPath, pathToFileURL } from 'node:url'

const repo = fileURLToPath(new URL('../../', import.meta.url))
// pathToFileURL (never string interpolation): repo paths containing '#', '?'
// or '%' must not truncate the URL, and Windows backslashes must survive.
const repoUrl = pathToFileURL(repo)
const read = (p: string): string => readFileSync(new URL(p, repoUrl), 'utf8')

/** The seven stylesheets copied verbatim from the sample page (appendix v3 §10). */
const SAMPLE_SHEETS = [
  'tokens.css',
  'dsh-base.css',
  'dsh-elevation-font.css',
  'dsh-scrollbar.css',
  'dsh-corner-shape.css',
  'dsh-focus.css',
  'theme.css',
] as const

/** The nine spec-pinned devDependencies (REQ-FR-WEB-FRONTEND-1, verbatim). */
const PINNED_DEPS: Readonly<Record<string, string>> = {
  '@types/node': '^22.20.5',
  '@types/react': '^18.3.12',
  '@types/react-dom': '^18.3.1',
  '@vitejs/plugin-react': '^4.7.0',
  react: '^18.2.0',
  'react-dom': '^18.2.0',
  typescript: '^6.0.3',
  vite: '^6.4.3',
  vitest: '^4.1.11',
}

describe('sample-source contract (REQ-FR-WEB-FRONTEND-2)', () => {
  it('copies_every_copied_stylesheet_byte_for_byte_from_the_sample_page', () => {
    for (const name of SAMPLE_SHEETS) {
      const sample = read(`doc/appendix-web-sample/${name}`)
      const copy = read(`web/src/styles/${name}`)
      expect(copy, `${name} must be a byte-for-byte sample copy`).toBe(sample)
    }
  })

  it('mounts_the_entry_shape', () => {
    const main = read('web/src/main.tsx')
    expect(main).toContain("getElementById('root')")
    expect(main).toContain('createRoot')
    // Every token sheet is imported by the entry, in sample order.
    for (const name of SAMPLE_SHEETS) {
      expect(main).toContain(`./styles/${name}`)
    }
    const html = read('web/index.html')
    expect(html).toContain('<div id="root"></div>')
    expect(html).toContain('/src/main.tsx')
  })
})

describe('dsh baseline contract (REQ-FR-WEB-FRONTEND-1)', () => {
  it('carries_the_dsh_version_baseline_and_gate_scripts', () => {
    const pkg: {
      devDependencies: Record<string, string>
      scripts: Record<string, string>
      type: string
    } = JSON.parse(read('web/package.json'))
    expect(pkg.type).toBe('module')
    expect(pkg.scripts.build).toBe('vite build')
    expect(pkg.scripts.test).toBe('vitest run')
    expect(pkg.scripts.typecheck).toBe('tsc --noEmit')
    for (const [name, version] of Object.entries(PINNED_DEPS)) {
      expect(pkg.devDependencies[name], `${name} pin`).toBe(version)
    }
    const vite = read('web/vite.config.ts')
    expect(vite).toContain("base: './'")
    expect(vite).toContain("target: 'es2022'")
    expect(vite).toContain("dedupe: ['react', 'react-dom']")
  })
})
