/** Whether one keydown is the New Session shortcut (the dsh `session.new`
 * command: `KeyN` + primary). Fires only outside a text field so a modifier+N
 * typed into the composer still inserts text; alt/shift are excluded so the
 * chord stays the documented one. */
export function isNewSessionShortcut(
  event: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'target'>,
): boolean {
  if (event.key.toLowerCase() !== 'n') return false
  if (!(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return false
  const target = event.target as { isContentEditable?: unknown, tagName?: unknown } | null
  const typing = target !== null
    && typeof target === 'object'
    && (target.isContentEditable === true
      || target.tagName === 'INPUT'
      || target.tagName === 'TEXTAREA'
      || target.tagName === 'SELECT')
  return !typing
}
