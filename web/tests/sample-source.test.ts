import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { fileURLToPath, pathToFileURL } from 'node:url'

const repo = fileURLToPath(new URL('../../', import.meta.url))
// pathToFileURL (never string interpolation): repo paths containing '#', '?'
// or '%' must not truncate the URL, and Windows backslashes must survive.
const repoUrl = pathToFileURL(repo)
const read = (p: string): string => readFileSync(new URL(p, repoUrl), 'utf8')

/** The seventeen stylesheets copied verbatim from the sample page
 * (W5-e-0a: six token sheets, the shell `theme.css`, and the ten component
 * sheets the sample `index.html` links). */
const SAMPLE_SHEETS = [
  'tokens.css',
  'dsh-base.css',
  'dsh-elevation-font.css',
  'dsh-scrollbar.css',
  'dsh-corner-shape.css',
  'dsh-focus.css',
  'theme.css',
  'layout.css',
  'sidebar.css',
  'conversation.css',
  'chat.css',
  'composer.css',
  'tool.css',
  'blocks.css',
  'logview.css',
  'modals.css',
  'roster.css',
] as const

/** The sample `index.html` link order: six selectors are declared in two
 * sheets, and CSS resolves them by source order. */
const SAMPLE_LINK_ORDER = [
  'tokens.css',
  'theme.css',
  'layout.css',
  'sidebar.css',
  'conversation.css',
  'chat.css',
  'composer.css',
  'tool.css',
  'blocks.css',
  'logview.css',
  'modals.css',
  'roster.css',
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
    // Every sampled sheet is imported by the entry.
    for (const name of SAMPLE_SHEETS) {
      expect(main).toContain(`./styles/${name}`)
    }
    const html = read('web/index.html')
    expect(html).toContain('<div id="root"></div>')
    expect(html).toContain('/src/main.tsx')
  })

  it('preserves_the_sample_stylesheet_order', () => {
    const main = read('web/src/main.tsx')
    const imported = main
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line.startsWith("import './styles/"))
      .map((line) => line.slice("import './styles/".length, -1))
    const orderOf = (name: string): number => imported.indexOf(name)
    const positions = SAMPLE_LINK_ORDER.map(orderOf)
    expect(positions).not.toContain(-1)
    for (let index = 1; index < positions.length; index += 1) {
      expect(positions[index], `${SAMPLE_LINK_ORDER[index]} sample order`).toBeGreaterThan(positions[index - 1])
    }
    // The slice-transcribed sheets follow the sample ones so their
    // roster-derived rules win over the declarations they duplicate.
    const lastSample = orderOf('roster.css')
    for (const name of ['plan-goal.css', 'schedule.css', 'terminal-jobs.css']) {
      expect(orderOf(name), `${name} after the sample sheets`).toBeGreaterThan(lastSample)
    }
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
