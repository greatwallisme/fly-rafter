/** Document view state belongs to tab records, including while their bodies are hidden. */
import type { TabId } from '../dockkit/contract/types.ts'

/**
 * Release retained view state on tab closure or owner disposal.
 * @returns a callback accepting the tab, its lifetime signal, and its store's forget action; repeated holds share one listener.
 */
export function retainDocumentTabs(): (tabId: TabId, signal: AbortSignal, forget: (tabId: TabId) => void) => void {
  const retained = new Map<AbortSignal, () => void>()
  return (tabId, signal, forgetTab) => {
    if (signal.aborted) { forgetTab(tabId); return }
    if (retained.has(signal)) return
    const forget = (): void => {
      signal.removeEventListener('abort', forget)
      retained.delete(signal)
      forgetTab(tabId)
    }
    retained.set(signal, forget)
    signal.addEventListener('abort', forget, { once: true })
  }
}

/**
 * One tab-record's lifetime signal.
 *
 * The dock kit does not model tab close as an event yet, so the document owner
 * derives the signal from the tab's presence: a `closeTab` tick aborts the
 * signal, which releases the tab's retained view state (the dsh occurrence
 * signal's contract, reduced to the one producer fr's embedder needs).
 */
export class TabLifetime {
  readonly signal: AbortSignal
  private readonly controller = new AbortController()

  constructor() {
    this.signal = this.controller.signal
  }

  /** @returns whether the tab record is still live. */
  get aborted(): boolean {
    return this.controller.signal.aborted
  }

  /** End the tab record (a real close or the owning surface's teardown). */
  close(): void {
    this.controller.abort()
  }
}
