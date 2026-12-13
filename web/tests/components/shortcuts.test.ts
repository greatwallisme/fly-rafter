import { describe, expect, it } from 'vitest'
import { ShortcutPersistence, initialShortcutConfig } from '../../src/components/shortcuts/persistence.ts'
import type { ShortcutDefinition } from '../../src/components/shortcuts/protocol.ts'
import { parseShortcutDocument } from '../../src/components/shortcuts/protocol.ts'
import { ShortcutRegistry } from '../../src/components/shortcuts/registry.ts'
import type { ShortcutCommandId } from '../../src/components/shortcuts/protocol.ts'

const command = (id: 'session.new' | 'shortcuts.open'): ShortcutDefinition => ({
  id,
  defaults: { 'web:linux': { code: id === 'session.new' ? 'KeyN' : 'Slash', modifiers: ['primary', 'alt'] } },
})

describe('dsh preference transactions', () => {
  it('commits only an accepted binding and survives reload, with unbound overrides intact', async () => {
    const stored = new Map<string, string>()
    const persistence = new ShortcutPersistence({
      read: () => stored.get('bindings') ?? null,
      write: raw => { stored.set('bindings', raw) },
    }, 'web', 'linux', true, () => {})
    persistence.setDefinitions([command('session.new')])
    const before = await persistence.readCurrent()
    const result = await persistence.edit({ type: 'set', id: 'session.new', binding: null }, before.revision)
    expect(result.status).toBe('saved')
    expect(parseShortcutDocument(stored.get('bindings') ?? null)).toEqual({
      schemaVersion: 1, profiles: { 'web:linux': { 'session.new': null } },
    })
    const reloaded = new ShortcutPersistence({ read: () => stored.get('bindings') ?? null, write: () => {} }, 'web', 'linux', true, () => {})
    reloaded.setDefinitions([command('session.new')])
    const snapshot = await reloaded.readCurrent()
    expect(snapshot.document.profiles['web:linux']?.['session.new']).toBeNull()
  })

  it('rejects a stale draft and a fixed-menu conflict without rewriting storage', async () => {
    let value: string | null = null
    const persistence = new ShortcutPersistence({ read: () => value, write: raw => { value = raw } }, 'web', 'linux', true, () => {})
    const definitions = [command('session.new'), command('shortcuts.open')]
    persistence.setDefinitions(definitions)
    const before = await persistence.readCurrent()
    const stale = await persistence.edit({ type: 'set', id: 'session.new', binding: { code: 'Slash', modifiers: ['primary', 'shift'] } }, initialShortcutConfig().revision)
    expect(stale.status).toBe('stale')
    const conflict = await persistence.edit({ type: 'set', id: 'session.new', binding: { code: 'ArrowUp', modifiers: ['alt'] } }, before.revision)
    // Linux admits only the dsh browser-safe combinations before the conflict pass.
    expect(conflict.status).toBe('conflict')
    expect(value).toBeNull()
  })

  it('dispatches the configured physics, not the default keycap', () => {
    const registry = new ShortcutRegistry('web', 'linux')
    let runs = 0
    registry.register({
      id: 'session.new' as ShortcutCommandId, label: () => 'New', aliases: [],
      defaults: { 'web:linux': { code: 'Slash', modifiers: ['primary'] } }, regions: ['editable'], modals: [],
      resolve: () => ({ status: 'handled', run: () => { runs++ } }),
    })
    registry.configure({ ...initialShortcutConfig(), status: 'ready', document: {
      schemaVersion: 1, profiles: { 'web:linux': { 'session.new': { code: 'Comma', modifiers: ['primary', 'shift'] } } },
    } })
    const gesture = { control: true, alt: false, shift: true, meta: false, repeat: false, composing: false, defaultPrevented: false, secondCode: undefined }
    expect(registry.dispatch({ ...gesture, code: 'Slash' }, { region: 'editable', modal: null, target: null }, () => {}).status).toBe('pass')
    expect(registry.dispatch({ ...gesture, code: 'Comma' }, { region: 'editable', modal: null, target: null }, () => {}).status).toBe('handled')
    expect(runs).toBe(1)
  })
})
