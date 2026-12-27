/** The browser-local workspace-change signal: row actions (pin/archive/
 * fork) and session creation mutate the workspace account server-side; the
 * sidebar's baseline hook listens for this event and re-reads the baseline
 * when the follow stream is unavailable or has not delivered the increment
 * yet. */
export const WORKSPACE_CHANGED_EVENT = 'fr-workspace-changed'

export function notifyWorkspaceChanged(): void {
  if (typeof window === 'undefined') return
  window.dispatchEvent(new Event(WORKSPACE_CHANGED_EVENT))
}
