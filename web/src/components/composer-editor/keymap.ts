/** dsh registerComposerKeymap: the same CRITICAL Lexical command priorities,
 * IME grace window, application Enter chords, and plain-text paste routing.
 */
import type { LexicalEditor } from 'lexical'
import {
  COMMAND_PRIORITY_CRITICAL, KEY_ARROW_DOWN_COMMAND, KEY_ARROW_UP_COMMAND, KEY_ENTER_COMMAND,
  KEY_ESCAPE_COMMAND, KEY_TAB_COMMAND, PASTE_COMMAND,
} from 'lexical'
import { mergeRegister } from '@lexical/utils'

export interface ComposerKeymapHandlers {
  arbitrate(key: 'up' | 'down' | 'enter' | 'escape' | 'tab' | 'tabBack', composing: boolean): boolean
  dismissPopup(): void
  canSubmit(): boolean
  submit(): void
  intakeFiles(files: readonly File[], directories?: ReadonlySet<File>): void
}

function composingEvent(event: KeyboardEvent, recent: () => boolean): boolean {
  // Legacy IME engines emit keyCode 229 instead of isComposing.
  // oxlint-disable-next-line typescript/no-deprecated
  return event.isComposing || event.keyCode === 229 || recent()
}

export function registerComposerKeymap(editor: LexicalEditor, handlers: ComposerKeymapHandlers): () => void {
  let composing = false
  let composingUntil = 0
  const sync = (): void => {
    editor.getRootElement()?.toggleAttribute('data-composer-composing', composing || editor.isComposing())
  }
  const start = (): void => { composing = true; sync() }
  const end = (): void => {
    composing = false
    composingUntil = Date.now() + 10
    editor.update(() => {}, { onUpdate: sync })
  }
  const recent = (): boolean => composing || Date.now() < composingUntil
  const arrow = (key: 'up' | 'down' | 'tab' | 'tabBack') => (event: KeyboardEvent | null): boolean => {
    if (handlers.arbitrate(key, event !== null && composingEvent(event, recent))) {
      event?.preventDefault()
      return true
    }
    return false
  }
  return mergeRegister(
    editor.registerRootListener((root, previous) => {
      previous?.removeEventListener('compositionstart', start)
      previous?.removeEventListener('compositionend', end)
      previous?.removeAttribute('data-composer-composing')
      composing = false
      composingUntil = 0
      root?.addEventListener('compositionstart', start)
      root?.addEventListener('compositionend', end)
      sync()
    }),
    editor.registerUpdateListener(sync),
    editor.registerCommand(KEY_ARROW_UP_COMMAND, arrow('up'), COMMAND_PRIORITY_CRITICAL),
    editor.registerCommand(KEY_ARROW_DOWN_COMMAND, arrow('down'), COMMAND_PRIORITY_CRITICAL),
    editor.registerCommand(KEY_TAB_COMMAND, event => arrow(event.shiftKey ? 'tabBack' : 'tab')(event), COMMAND_PRIORITY_CRITICAL),
    editor.registerCommand(KEY_ESCAPE_COMMAND, event => {
      handlers.dismissPopup()
      if (handlers.arbitrate('escape', composingEvent(event, recent))) {
        event.preventDefault()
        return true
      }
      return false
    }, COMMAND_PRIORITY_CRITICAL),
    editor.registerCommand(KEY_ENTER_COMMAND, event => {
      if (event !== null && (event.altKey || event.getModifierState('AltGraph')
        || (event.ctrlKey && event.metaKey) || (event.shiftKey && (event.ctrlKey || event.metaKey)))) return true
      if (event?.shiftKey === true) return false
      if (event !== null && composingEvent(event, recent)) return true
      if (handlers.arbitrate('enter', false)) {
        event?.preventDefault()
        return true
      }
      event?.preventDefault()
      if (event?.repeat === true || !handlers.canSubmit()) return true
      handlers.submit()
      return true
    }, COMMAND_PRIORITY_CRITICAL),
    editor.registerCommand(PASTE_COMMAND, event => {
      const data = (event as ClipboardEvent).clipboardData ?? null
      if (data === null) return false
      const files: File[] = []
      const directories = new Set<File>()
      for (const item of data.items) {
        if (item.kind !== 'file') continue
        const file = item.getAsFile()
        if (file === null) continue
        files.push(file)
        if (typeof item.webkitGetAsEntry === 'function' && item.webkitGetAsEntry()?.isDirectory === true) directories.add(file)
      }
      if (files.length > 0) handlers.intakeFiles(files, directories.size === 0 ? undefined : directories)
      return false
    }, COMMAND_PRIORITY_CRITICAL),
  )
}
