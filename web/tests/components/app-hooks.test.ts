import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

const APP_DIR = join(import.meta.dirname, '..', '..', 'src', 'app')
const HOOK_FILES = [
  'use-approval-question-bridge.ts',
  'use-goal-live.ts',
  'use-session-actions.ts',
  'use-session-commands.ts',
  'use-session-drafts.ts',
  'use-session-presets.ts',
  'use-session-rows.ts',
  'use-session-shortcuts.ts',
  'use-session-stream.ts',
  'use-session-surface.tsx',
  'use-workspace-shell.ts',
] as const

describe('app hook store ownership', () => {
  it('receives appStore through its input instead of importing the singleton', () => {
    for (const file of HOOK_FILES) {
      const source = readFileSync(join(APP_DIR, file), 'utf8')
      expect(source, file).not.toMatch(/import\s*\{\s*appStore\s*\}\s*from\s*['"]\.\.\/state\/app-store\.ts['"]/)
      expect(source, file).toContain('appStore: AppStore')
      expect(source, file).toMatch(/const\s*\{[^}]*\bappStore\b[^}]*\}\s*=\s*input/)
    }
  })

  it('App.tsx is the composition root that wires the singleton', () => {
    const app = readFileSync(join(import.meta.dirname, '..', '..', 'src', 'App.tsx'), 'utf8')
    expect(app).toContain("import { appStore } from './state/app-store.ts'")
    expect(app).toMatch(/useSessionActions\(\{\s*appStore/)
  })

  it('opens the follow stream with the dsh standing history window (WEB-04)', () => {
    const source = readFileSync(join(APP_DIR, 'use-session-stream.ts'), 'utf8')
    // dsh `events.open(HISTORY_PAGE_OPTIONS)` — the snapshot window carries
    // the 500-message cap and the 50/2 turn window; the bare request would
    // fall back to the backend's unaligned 50-message cut.
    expect(source).toContain('maxMessages: HISTORY_PAGE_OPTIONS.maxMessages')
    expect(source).toContain('turnWindow: HISTORY_PAGE_OPTIONS.turnWindow')
  })
})
