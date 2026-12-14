/** Browser-local General presentation preferences (dsh ui-chat settings).
 * fr has no ui-chat settings row, so these preferences belong beside its theme
 * mirror; no synthetic settings namespace is introduced.
 */
import { useSyncExternalStore } from 'react'
export const TRANSCRIPT_VIEW_MODES = ['compact', 'standard', 'detailed', 'verbose'] as const
export type TranscriptViewMode = typeof TRANSCRIPT_VIEW_MODES[number]
export type CollapseTiming = 'completion' | 'next-input'
export interface ChatPreferences {
  readonly transcriptView: TranscriptViewMode
  readonly collapseTiming: CollapseTiming
  readonly codingView: boolean
}
export interface PreferenceStorage { getItem(key: string): string | null, setItem(key: string, value: string): void }
const DEFAULTS: ChatPreferences = { transcriptView: 'detailed', collapseTiming: 'completion', codingView: true }
const listeners = new Set<() => void>()
let current: ChatPreferences | undefined
function storage(): PreferenceStorage | undefined {
  try { return typeof localStorage === 'undefined' ? undefined : localStorage } catch { return undefined }
}
function storageRead(store: PreferenceStorage | undefined, key: string): string | null {
  try { return store?.getItem(key) ?? null } catch { return null }
}
function storageWrite(store: PreferenceStorage | undefined, key: string, value: string): void {
  try { store?.setItem(key, value) } catch { /* Restricted storage keeps the in-memory preference. */ }
}
export function readChatPreferences(store?: PreferenceStorage): ChatPreferences {
  if (store === undefined) return current ?? DEFAULTS
  const view = storageRead(store, 'fr-chat-transcript-view')
  const timing = storageRead(store, 'fr-chat-collapse-timing')
  return {
    transcriptView: TRANSCRIPT_VIEW_MODES.find(value => value === view) ?? DEFAULTS.transcriptView,
    collapseTiming: timing === 'next-input' || timing === 'completion' ? timing : DEFAULTS.collapseTiming,
    codingView: storageRead(store, 'fr-chat-coding-view') !== 'false',
  }
}
function snapshot(): ChatPreferences {
  if (current === undefined) current = readChatPreferences(storage())
  return current
}
export function writeChatPreferences(patch: Partial<ChatPreferences>, store?: PreferenceStorage): ChatPreferences {
  const base = store === undefined ? snapshot() : readChatPreferences(store)
  const next = { ...base, ...patch }
  const target = store ?? storage()
  storageWrite(target, 'fr-chat-transcript-view', next.transcriptView)
  storageWrite(target, 'fr-chat-collapse-timing', next.collapseTiming)
  storageWrite(target, 'fr-chat-coding-view', String(next.codingView))
  if (store === undefined) { current = next; for (const listener of listeners) listener() }
  return next
}
export function useChatPreferences(): ChatPreferences {
  return useSyncExternalStore(listener => { listeners.add(listener); return () => { listeners.delete(listener) } }, snapshot, () => DEFAULTS)
}
export interface PresentationPolicy {
  readonly foldCompletedTurns: boolean
  readonly settledReasoningPreview: boolean
}
export function presentationPolicyFor(preferences: Pick<ChatPreferences, 'transcriptView' | 'collapseTiming'>): PresentationPolicy {
  return {
    foldCompletedTurns: preferences.transcriptView !== 'verbose',
    settledReasoningPreview: preferences.transcriptView !== 'compact',
  }
}

/** A completed turn folds immediately, or after the first newer input arrives.
 * Running turns never fold under next-input: otherwise a live model would lose
 * its work details as soon as the user queues a steering message.
 */
export function shouldFoldTurn(
  preferences: Pick<ChatPreferences, 'transcriptView' | 'collapseTiming'>,
  completed: boolean,
  newerInput: boolean,
): boolean {
  return completed && preferences.transcriptView !== 'verbose'
    && (preferences.collapseTiming === 'completion' || newerInput)
}
