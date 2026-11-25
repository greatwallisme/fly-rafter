/** The per-session projection value store (W3-c; the dsh
 * `ProjectionValueStore` — api/session-controller/src/client/sessions/
 * projection-store.ts — semantics transcribed line-for-line).
 *
 * The host is the only computation site; the client holds finished whole
 * values per key in one of two row kinds. A `sequenced` row (`{value,seq}`)
 * comes from the connected host — a follow opening baseline, a control
 * replacement frame, or a session.projections read — and merges under
 * higher-seq-wins against other sequenced rows. A `cached` row (`{value}`)
 * comes from a host view of a persisted checkpoint and yields to every
 * sequenced write. A key the store has never seen reads `undefined`
 * (capability absent).
 */

/** One projection value row. */
type Row = { readonly kind: 'cached', readonly value: unknown }
  | { readonly kind: 'sequenced', readonly value: unknown, readonly seq: number }

/** One session's projection values (the dsh framework semantics). */
export class ProjectionValueStore {
  private readonly rows = new Map<string, Row>()
  private readonly listeners = new Set<() => void>()
  private snapshotCache: Readonly<Record<string, unknown>> | undefined

  /** The current whole value for a key (`undefined` while absent). */
  get(key: string): unknown {
    return this.rows.get(key)?.value
  }

  /** Read one row's seq (`undefined` for absent and cached rows). */
  seqOf(key: string): number | undefined {
    const row = this.rows.get(key)
    return row?.kind === 'sequenced' ? row.seq : undefined
  }

  /** Every current value as one reference-stable snapshot. */
  values(): Readonly<Record<string, unknown>> {
    if (this.snapshotCache === undefined) {
      const values: Record<string, unknown> = {}
      for (const [key, row] of this.rows) values[key] = row.value
      this.snapshotCache = Object.freeze(values)
    }
    return this.snapshotCache
  }

  /** Subscribe to any-key changes; returns the disposer. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  /** Apply one finished value from the session control stream: higher seq
   * wins among sequenced rows; replays and stale frames drop. A cached row
   * has no comparable seq and always yields. */
  apply(key: string, value: unknown, seq: number): void {
    const row = this.rows.get(key)
    if (row?.kind === 'sequenced' && seq <= row.seq) return
    this.rows.set(key, { kind: 'sequenced', value, seq })
    this.changed()
  }

  /** Fill keys from a host block labeled cached (the follow snapshot's
   * persisted-checkpoint view or the control baseline): a cached value
   * lands only where no sequenced row exists. */
  applyCached(values: Readonly<Record<string, unknown>>): void {
    for (const key of Object.keys(values)) {
      if (this.rows.get(key)?.kind === 'sequenced') continue
      this.rows.set(key, { kind: 'cached', value: values[key] })
      this.changed()
    }
  }

  /** Notify the listeners (the snapshot cache rebuilds lazily on read). */
  private changed(): void {
    this.snapshotCache = undefined
    for (const listener of this.listeners) listener()
  }
}

/** The per-session projection value stores (the dsh one-per-Session
 * `ProjectionValueStore` cells; keyed by session id). */
export class ProjectionStores {
  private readonly cells = new Map<string, ProjectionValueStore>()

  /** The store for one session (create-on-demand, cached — the dsh
   * identity-stable-face judgment). */
  store(sessionId: string): ProjectionValueStore {
    let cell = this.cells.get(sessionId)
    if (cell === undefined) {
      cell = new ProjectionValueStore()
      this.cells.set(sessionId, cell)
    }
    return cell
  }

  /** Drop one session's store (the disposal edge; a returning id is a
   * re-created session whose first baseline re-seeds). */
  drop(sessionId: string): void {
    this.cells.delete(sessionId)
  }
}

/** The module-singleton store table the hooks bind to. */
export const projectionStores = new ProjectionStores()

