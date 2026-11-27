/** The settings describe mirror (W6-d; the dsh
 * `ui-settings/src/client/settings-mirror.ts` transcribed).
 *
 * The one `settings.describe` reader in the browser: every settings surface
 * derives from this store, so startup cost and freshness are properties of
 * this class rather than of how many features own a preference. The host
 * stays the fact source; the mirror re-reads on the invalidations its owning
 * surface subscribes to and folds write answers in through `acceptView`.
 *
 * Concurrency invariants (all dsh-verified, none simplifiable):
 * - at most one wire read is in flight; a `load()` arriving during it marks
 *   exactly one rerun (so an invalidation is neither lost nor duplicated);
 * - the in-flight slot clears in the same synchronous segment that observes
 *   `rerun === false`, because a `.finally()` runs one microtask later and a
 *   `load()` landing in that gap would mark a rerun nobody reads;
 * - every accepted write answer bumps `generation`, so a read that started
 *   before the write cannot publish a document older than it.
 */

import type { SettingsDescribeValue, SettingsNamespaceView } from '../api/settings.ts'

/** Mirror state every derived settings surface renders from. */
export interface SettingsMirrorSnapshot {
  /** `ready` survives later failed refreshes (the held view keeps serving);
   * `idle` means no answer is held and no read is running. */
  readonly status: 'idle' | 'loading' | 'ready'
  /** The last good answer; undefined until the first success. */
  readonly view: SettingsDescribeValue | undefined
  /** The latest refresh failure message, cleared by the next success. */
  readonly error: string | null
}

const INITIAL: SettingsMirrorSnapshot = Object.freeze({ status: 'idle', view: undefined, error: null })

/** The read one describe refresh performs; injected so the mirror stays
 * transport-agnostic (the api module owns the wire). */
export type DescribeRead = () => Promise<SettingsDescribeValue>

/** Serializes every describe read behind one snapshot. */
export class SettingsDescribeMirror {
  private snapshot: SettingsMirrorSnapshot = INITIAL
  private readonly listeners = new Set<() => void>()
  private inFlight: Promise<void> | undefined
  private rerun = false
  private generation = 0

  constructor(private readonly read: DescribeRead) {}

  /** The current snapshot (stable reference until the next change). */
  getSnapshot(): SettingsMirrorSnapshot {
    return this.snapshot
  }

  /** Observe snapshot replacements. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  /** Re-read the host. A call during an in-flight read marks one rerun after
   * it settles instead of racing a second wire read. */
  load(): Promise<void> {
    if (this.inFlight !== undefined) {
      this.rerun = true
      return this.inFlight
    }
    // Own the slot before the loading publication can synchronously reenter load().
    const run = Promise.resolve().then(() => this.run())
    this.inFlight = run
    return run
  }

  /** Resolve once an answer is held, reading only from `idle`. */
  ensure(): Promise<void> {
    if (this.inFlight !== undefined) return this.inFlight
    if (this.snapshot.status === 'idle') return this.load()
    return Promise.resolve()
  }

  /** Fold one write answer's namespace view into the held view without a wire
   * read, and invalidate any read still in flight. With no held document the
   * answer is not published as a partial document; an in-flight read reruns so
   * it cannot publish a document fetched before the write committed. */
  acceptView(view: SettingsNamespaceView): void {
    const before = this.snapshot
    this.generation += 1
    if (this.inFlight !== undefined) this.rerun = true
    if (before.view === undefined) return
    const namespaces = before.view.namespaces.some(row => row.ns === view.ns)
      ? before.view.namespaces.map(row => (row.ns === view.ns ? view : row))
      : [...before.view.namespaces, view]
    this.publish({ ...before, view: { ...before.view, namespaces } })
  }

  /** One held namespace row, or undefined while unanswered or unregistered. */
  namespace(ns: string): SettingsNamespaceView | undefined {
    return this.snapshot.view?.namespaces.find(row => row.ns === ns)
  }

  private async run(): Promise<void> {
    try {
      do {
        const before = this.snapshot
        if (before.status === 'idle') this.publish({ ...before, status: 'loading' })
        // Cleared immediately before the wire read goes out: a load() marked
        // earlier (including one reentering from the loading publish above)
        // is covered by this very read, while one landing after needs the rerun.
        this.rerun = false
        const generation = ++this.generation
        let outcome: { readonly view: SettingsDescribeValue } | { readonly failure: string }
        try {
          outcome = { view: await this.read() }
        } catch (error) {
          outcome = { failure: error instanceof Error ? error.message : String(error) }
        }
        // A write answer invalidates a document read before that write committed.
        if (generation !== this.generation) continue
        if ('view' in outcome) {
          this.publish({ status: 'ready', view: outcome.view, error: null })
        } else {
          const held = this.snapshot
          // No answer yet: fall back to idle so `ensure` retries; with one, the
          // held view keeps serving and only the error field reports the miss.
          this.publish({
            status: held.view === undefined ? 'idle' : 'ready',
            view: held.view,
            error: outcome.failure,
          })
        }
      } while (this.rerun)
    } finally {
      this.inFlight = undefined
    }
  }

  private publish(next: SettingsMirrorSnapshot): void {
    this.snapshot = Object.freeze(next)
    for (const listener of this.listeners) listener()
  }
}
