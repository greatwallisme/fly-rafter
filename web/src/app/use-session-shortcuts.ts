import { steerAll } from '../api/queue.ts'
import { WebShortcuts, shortcutT } from '../components/shortcuts/ShortcutShell.tsx'
import type { ShortcutCatalogEntry, ShortcutCommand } from '../components/shortcuts/types.ts'
import type { AppStore } from '../state/app-store.ts'
import { projectionStores } from '../state/projections.ts'
import { useEffect } from 'react'
import { isNewSessionShortcut } from './shortcuts.ts'

export interface useSessionShortcutsInput {
  appStore: AppStore
  composerInputRef: import('react').MutableRefObject<HTMLDivElement | null>
  newSession: (agentPreset?: string) => Promise<void>
  newSessionShortcut: ShortcutCatalogEntry | undefined
  /** Runs after a shortcut-created session commits (the WEB-08 face: the
   * conversation panel shows the new session from any panel). */
  onSessionCreated: () => void
  queueMutable: boolean
  running: boolean
  scheduleRpc: import('../transport/rpc.ts').RpcCaller
  shortcuts: WebShortcuts
}

/** Shortcut catalog installation, command registration, and global key handling. */
export function useSessionShortcuts(input: useSessionShortcutsInput) {
  const { appStore, composerInputRef, newSession, newSessionShortcut, onSessionCreated, queueMutable, running, scheduleRpc, shortcuts } = input

  useEffect(() => shortcuts.install(), [shortcuts])

  // Configurable commands share the catalog, conflict validation and keyboard dispatcher.
  useEffect(() => {
    const commands: ShortcutCommand[] = [
      {
        id: 'shortcuts.open' as ShortcutCommand['id'],
        label: () => shortcutT('open'), aliases: ['shortcuts', 'keyboard shortcuts'],
        defaults: { 'web:linux': { code: 'Slash', modifiers: ['primary'] }, 'web:macos': { code: 'Slash', modifiers: ['primary'] }, 'web:windows': { code: 'Slash', modifiers: ['primary'] } },
        regions: ['page', 'editable', 'terminal'], modals: ['settings', 'shortcuts'],
        resolve: ({ modal }) => modal !== null && modal !== 'settings' && modal !== 'shortcuts'
          ? { status: 'blocked', reason: 'modal' }
          : { status: 'handled', run: () => { shortcuts.store.actions.open() } },
      },
      {
        id: 'session.new' as ShortcutCommand['id'],
        label: () => '新会话', aliases: ['new session'],
        defaults: { 'web:macos': { code: 'KeyN', modifiers: ['primary', 'alt'] }, 'web:windows': { code: 'KeyN', modifiers: ['primary', 'alt'] } },
        regions: ['page', 'editable'], modals: [],
        resolve: () => ({ status: 'handled', run: () => { void newSession().then(() => { onSessionCreated() }).catch(() => {}) } }),
      },
    ]
    const disposals = commands.map(command => shortcuts.register(command))
    return () => { for (const dispose of disposals) dispose() }
  }, [shortcuts, newSession])

  // The ⌘N / Ctrl+N global shortcut (A2, the dsh `session.new` command,
  // `KeyN` + primary — web adds alt but the plain chord is the documented
  // one). Fires only outside a text field so typing "n" with a modifier into
  // the composer keeps working; the new-session button carries the same chord
  // visually.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      if (isNewSessionShortcut(event) && newSessionShortcut === undefined) {
        event.preventDefault()
        void newSession().then(() => { onSessionCreated() }).catch(() => {})
        return
      }
      if (event.key !== 'Enter' || !(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey) return
      const owner = event.target instanceof Node ? appStore.getSnapshot().sessions.selectedId : undefined
      if (owner === undefined || !(event.target instanceof HTMLElement)
        || event.target.closest('#composerInput') === null) return
      const input = composerInputRef.current
      if (input !== null && input.innerText.trim() !== '') return
      if (!running || !queueMutable) return
      event.preventDefault()
      void (async () => {
        const inbox = projectionStores.store(owner).get('inbox') as { 'next-turn'?: readonly { id: string }[] } | undefined
        const queued = inbox?.['next-turn'] ?? []
        await steerAll(scheduleRpc, owner, queued.map((item) => item.id)).catch(() => {
          appStore.toast('插话发送失败，请重试。')
        })
      })()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => { document.removeEventListener('keydown', onKeyDown) }
  }, [appStore, newSession, scheduleRpc, running, queueMutable, newSessionShortcut])
}
