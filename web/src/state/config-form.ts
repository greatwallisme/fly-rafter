/** Per-namespace configuration forms (W6-d; the dsh
 * `ui-settings/src/client/config-form.ts` transcribed).
 *
 * One namespace's derived view over the shared describe mirror, plus that
 * namespace's serialized host writes. Writes carry the latest known namespace
 * revision, fold their answers back into the mirror, and serialize behind
 * each other so a queued operation always compares against the committed
 * version.
 */

import type { SettingsNamespaceView, SettingsPathOp } from '../api/settings.ts'
import type { SettingsDescribeMirror } from './settings-mirror.ts'

/** One namespace's sync state. */
export interface ConfigFormSnapshot {
  /** `loading` until the first accepted section, `ready` while one stands,
   * and `unavailable` when the namespace is not served to this client. */
  readonly status: 'loading' | 'ready' | 'unavailable'
  /** Last accepted schema-resolved section; undefined before acceptance. */
  readonly value: unknown
  /** Composition layer the host resolved `value` over; what a field reverts
   * to once cleared. */
  readonly base: unknown
  /** Raw user layer as stored. A field's PRESENCE here marks it overridden —
   * an override equal to the composition default is still an override, and
   * comparing values could not see it. */
  readonly user: unknown
  /** Namespace revision fencing the next write; undefined before the first
   * host view. */
  readonly revision: number | undefined
  /** Whether the host document accepts writes. */
  readonly writable: boolean
}

const INITIAL: ConfigFormSnapshot = Object.freeze({
  status: 'loading',
  value: undefined,
  base: undefined,
  user: undefined,
  revision: undefined,
  writable: false,
})

/** The wire write the controller performs (injected so the form stays
 * transport-agnostic). */
export type MutateWrite = (
  ns: string,
  ops: readonly SettingsPathOp[],
  expectedRevision: number | undefined,
) => Promise<SettingsNamespaceView>

/** One namespace's form controller. */
export class ConfigFormController {
  private snapshot: ConfigFormSnapshot = INITIAL
  private readonly listeners = new Set<() => void>()
  private readonly unsubscribe: () => void
  private tail: Promise<void> = Promise.resolve()
  private writeGeneration = 0
  private disposed = false
  /** Revision answered by a superseded write still ahead of the mirror: the
   * mirror only folds the LATEST settlement in, so a queued successor takes
   * its fence from here first. */
  private pendingRevision: number | undefined
  /** The last write refusal's message (the host's `settings/rejected` text). */
  private lastErrorMessage: string | undefined

  constructor(
    private readonly ns: string,
    private readonly mirror: SettingsDescribeMirror,
    private readonly write: MutateWrite,
  ) {
    this.unsubscribe = mirror.subscribe(() => {
      this.derive()
    })
    this.derive()
  }

  /** The current snapshot (stable reference until the next change). */
  getSnapshot(): ConfigFormSnapshot {
    return this.snapshot
  }

  /** Observe snapshot replacements. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  /** Queue one field write. */
  set(field: string, value: unknown): Promise<boolean> {
    return this.mutate([{ op: 'set', path: [field], value }])
  }

  /** Queue one field clear, so the field re-inherits the composition layer. */
  unset(field: string): Promise<boolean> {
    return this.mutate([{ op: 'unset', path: [field] }])
  }

  /** The last write refusal's message, when the host rejected a save. */
  lastError(): string | undefined {
    return this.lastErrorMessage
  }

  /** Queue one atomic namespace mutation. */
  mutate(ops: readonly SettingsPathOp[], expectedRevision?: number): Promise<boolean> {
    const owned = structuredClone(ops) as SettingsPathOp[]
    const generation = ++this.writeGeneration
    return this.enqueue(async () => {
      const revision = expectedRevision ?? this.pendingRevision ?? this.snapshot.revision
      let answer: SettingsNamespaceView
      try {
        answer = await this.write(this.ns, owned, revision)
      } catch (error) {
        this.lastErrorMessage = error instanceof Error ? error.message : String(error)
        await this.recover(generation)
        return false
      }
      this.lastErrorMessage = undefined
      if (this.disposed) return true
      if (generation === this.writeGeneration) {
        this.pendingRevision = undefined
        this.mirror.acceptView(answer)
      } else {
        this.pendingRevision = answer.revision
      }
      return true
    })
  }

  /** Stop queued operations, stop deriving, and wait for the current wire
   * call to settle. */
  async dispose(): Promise<void> {
    this.disposed = true
    this.writeGeneration += 1
    this.unsubscribe()
    await this.tail
  }

  /** Reload host state for the latest failed write; superseded failures
   * leave recovery to it. */
  private async recover(generation: number): Promise<void> {
    if (this.disposed || generation !== this.writeGeneration) return
    this.pendingRevision = undefined
    await this.mirror.load()
  }

  private enqueue(operation: () => Promise<boolean>): Promise<boolean> {
    if (this.disposed) return Promise.resolve(false)
    const task = this.tail.then(async () => {
      if (this.disposed) return false
      return await operation()
    })
    // The returned task carries its own settlement to the caller; the queue
    // tail is kept fulfilled so one failed subscriber cannot strand later
    // operations.
    this.tail = task.then(
      () => {},
      () => {},
    )
    return task
  }

  private derive(): void {
    if (this.disposed) return
    const mirrored = this.mirror.getSnapshot()
    if (mirrored.view === undefined) return
    const { writable } = mirrored.view
    const view = mirrored.view.namespaces.find(candidate => candidate.ns === this.ns)
    if (view === undefined) {
      this.publish({ ...this.snapshot, status: 'unavailable', writable })
      return
    }
    // Sections are plain objects by construction; an array is not a section
    // this form can edit (the dsh `decode` refusal). A served namespace whose
    // composed value is null (no config row yet, e.g. agent-loop) is an empty
    // section the schema can render defaults over — treating it as unavailable
    // left the Agent 循环 card a dead end. A row without a schema still stays
    // unavailable (no controls to render).
    const hasSchema = view.schema !== null && view.schema !== undefined
    const editable = view.value === null
      ? hasSchema
      : typeof view.value === 'object' && !Array.isArray(view.value)
    const value = view.value === null ? {} : view.value
    this.publish({
      ...this.snapshot,
      revision: view.revision,
      base: view.base,
      user: view.user,
      writable,
      ...editable
        ? { status: 'ready' as const, value }
        : { status: 'unavailable' as const, value: undefined },
    })
  }

  private publish(next: ConfigFormSnapshot): void {
    this.snapshot = Object.freeze(next)
    for (const listener of this.listeners) listener()
  }
}
