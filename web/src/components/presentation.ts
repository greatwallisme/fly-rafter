/** Session-row presentation helpers: the dsh client projections transcribed
 * line-for-line (W1-e-3 sample fidelity).
 *
 * `displayTitleOf` is the dsh `displayTitleOf` (client/sessions/service.ts:
 * durable title, project directory basename, then the raw id). The status
 * dot map is the sample app.js `dotClass` verbatim.
 */

/** The basename of one workspace path (the dsh `workspaceTitleOf`, verbatim:
 * trim trailing separators of both kinds, then slice after the last one). */
export function workspaceTitleOf(cwd: string): string {
  const trimmed = cwd.replace(/[/\\]+$/, '')
  const index = Math.max(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
  return index === -1 ? trimmed : trimmed.slice(index + 1)
}

/** The dsh display title chain: title, then cwd basename, then the id
 * (`title !== undefined` — an empty durable title renders as the empty
 * string, exactly as dsh renders it). */
export function displayTitleOf(title: string | undefined, cwd: string | undefined, id: string): string {
  if (title !== undefined) return title
  if (cwd !== undefined && cwd !== '') {
    const base = workspaceTitleOf(cwd)
    if (base !== '') return base
  }
  return id
}

/** The dsh ui-workspace sidebar row title (Rows.tsx:49 verbatim + the
 * `session.new`/`session.untitled` locale strings): a blank row renders the
 * new-session label, an untitled row renders 未命名 — never the workspace
 * basename, so same-workspace untitled rows stay distinguishable (WEB-14).
 * The page-header crumb keeps the `displayTitleOf` chain (a different dsh
 * surface). */
export function sessionRowTitleOf(row: { readonly blank?: boolean, readonly title?: string }): string {
  return (row.blank ?? false) ? '新会话' : (row.title || '未命名')
}

import type { SessionReadState } from '../api/session-status.ts'

/** One row's derived completion flags (the dsh session-status view). */
export interface SessionCompletion {
  readonly unread: boolean
  readonly failed: boolean
}

/** The dsh `reconcileStatus` derivation: manual unread or an unviewed
 * completed turn raises unread; failure is unread AND the ended turn failed. */
export function completionOf(
  record: SessionReadState | undefined,
  sessionId: string,
  viewingId: string | undefined,
): SessionCompletion {
  if (record === undefined) return { unread: false, failed: false }
  const unread = record.manualUnread
    || (sessionId !== viewingId && record.completedTurn > record.readTurn)
  return { unread, failed: unread && record.failed }
}

/** The row status dot class (sample app.js `dotClass` verbatim plus failed). */
export function dotClass(state: 'running' | 'failed' | 'completed' | 'waiting' | 'idle'): string {
  if (state === 'running') return 'dotRunning'
  if (state === 'failed') return 'dotFailed'
  if (state === 'completed') return 'dotCompleted'
  if (state === 'waiting') return 'dotWaiting'
  return 'dotIdle'
}

/** The row status derived from one backend row (running wins, then failed
 * unread, then unread completed; non-running with no completion is idle). */
export function rowStateOf(
  row: { running: boolean },
  completion?: SessionCompletion,
): 'running' | 'failed' | 'completed' | 'waiting' | 'idle' {
  if (row.running) return 'running'
  if (completion?.failed === true) return 'failed'
  if (completion?.unread === true) return 'completed'
  return 'idle'
}

/** The session-list watermark base (sample app.js `WATERMARK_BASE`). */
export const WATERMARK_BASE = 5

/** A short relative time label (the sample row `time` column). An absent or
 * zero timestamp renders the unknown dash — the UI never fabricates recency. */
export function relativeTime(updatedAt: number, now: number): string {
  if (updatedAt <= 0) return '—'
  const seconds = Math.max(0, Math.round((now - updatedAt) / 1000))
  if (seconds < 60) return '刚刚'
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return `${String(minutes)}分钟`
  const hours = Math.floor(minutes / 60)
  if (hours < 24) return `${String(hours)}小时`
  const days = Math.floor(hours / 24)
  if (days < 30) return `${String(days)}天`
  return '1个月+'
}
