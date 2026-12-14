import { useEffect, useState, useSyncExternalStore } from 'react'
import { fetchChangesDiff, fetchChangesSummary, type ChangesSummary } from '../../api/deliverables.ts'
import { appStore } from '../../state/app-store.ts'

export type ChangesSummaryState = ChangesSummary | 'missing' | 'error' | 'loading'
export type ChangesDiffState = Awaited<ReturnType<typeof fetchChangesDiff>> | 'error' | 'loading'

interface Coordinate { readonly connection: number; readonly key: string }
interface ReadState {
  readonly connection: number
  readonly summary: ReadonlyMap<string, ChangesSummaryState>
  readonly diff: ReadonlyMap<string, ChangesDiffState>
}
let state: ReadState = { connection: appStore.getSnapshot().connection.generation, summary: new Map(), diff: new Map() }
const inflightSummary = new Map<string, Promise<void>>()
const inflightDiff = new Map<string, Promise<void>>()
const listeners = new Set<() => void>()

function coordinate(sessionId: string, seq: number, index?: number): Coordinate {
  return { connection: appStore.getSnapshot().connection.generation, key: `${sessionId}:${String(seq)}${index === undefined ? '' : `:${String(index)}`}` }
}
function snapshot(): ReadState {
  const connection = appStore.getSnapshot().connection.generation
  if (state.connection !== connection) {
    state = { connection, summary: new Map(), diff: new Map() }
    inflightSummary.clear()
    inflightDiff.clear()
  }
  return state
}
function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}
function publish(coordinate: Coordinate, kind: 'summary' | 'diff', value: ChangesSummaryState | ChangesDiffState): void {
  if (snapshot().connection !== coordinate.connection) return
  state = kind === 'summary' ? { ...state, summary: new Map(state.summary).set(coordinate.key, value as ChangesSummaryState) }
    : { ...state, diff: new Map(state.diff).set(coordinate.key, value as ChangesDiffState) }
  for (const listener of listeners) listener()
}

export function useChangesSummary(sessionId: string, seq: number): ChangesSummaryState {
  const current = useSyncExternalStore(subscribe, snapshot, snapshot)
  const key = `${sessionId}:${String(seq)}`
  useEffect(() => { loadChangesSummary(sessionId, seq) }, [sessionId, seq, current.connection])
  return current.summary.get(key) ?? 'loading'
}

/** Publish only at the fixed physical connection and point this read was initiated for. */
export function loadChangesSummary(sessionId: string, seq: number, retry = false): void {
  const coordinateForRead = coordinate(sessionId, seq)
  if (!retry && (snapshot().summary.has(coordinateForRead.key) || inflightSummary.has(coordinateForRead.key))) return
  if (retry) state = { ...snapshot(), summary: new Map(snapshot().summary).set(coordinateForRead.key, 'loading') }
  const read = fetchChangesSummary(sessionId, seq).then(
    value => { if (inflightSummary.get(coordinateForRead.key) === read) publish(coordinateForRead, 'summary', value) },
    () => { if (inflightSummary.get(coordinateForRead.key) === read) publish(coordinateForRead, 'summary', 'error') },
  )
    .finally(() => { if (inflightSummary.get(coordinateForRead.key) === read) inflightSummary.delete(coordinateForRead.key) })
  inflightSummary.set(coordinateForRead.key, read)
}

/** The diff shares its read with hover and review, and reissues only on error/reconnect, not on every mount. */
export function useChangesDiff(sessionId: string, seq: number, index: number | undefined): {
  readonly state: ChangesDiffState | undefined
  readonly retry: () => void
} {
  const current = useSyncExternalStore(subscribe, snapshot, snapshot)
  const [revision, setRevision] = useState(0)
  const key = `${sessionId}:${String(seq)}:${String(index)}`
  const connection = current.connection
  useEffect(() => {
    if (index === undefined) return
    loadChangesDiff(sessionId, seq, index, revision > 0)
  }, [sessionId, seq, index, key, revision, connection])
  return { state: index === undefined ? undefined : current.diff.get(key) ?? 'loading', retry: () => { setRevision(value => value + 1) } }
}

/** A retry explicitly replaces the read generation while retaining no stale publisher. */
export function loadChangesDiff(sessionId: string, seq: number, index: number, retry = false): void {
  const coordinateForRead = coordinate(sessionId, seq, index)
  if (!retry && (snapshot().diff.has(coordinateForRead.key) || inflightDiff.has(coordinateForRead.key))) return
  if (retry) state = { ...snapshot(), diff: new Map(snapshot().diff).set(coordinateForRead.key, 'loading') }
  const read = fetchChangesDiff(sessionId, seq, index).then(
    value => { if (inflightDiff.get(coordinateForRead.key) === read) publish(coordinateForRead, 'diff', value) },
    () => { if (inflightDiff.get(coordinateForRead.key) === read) publish(coordinateForRead, 'diff', 'error') },
  ).finally(() => { if (inflightDiff.get(coordinateForRead.key) === read) inflightDiff.delete(coordinateForRead.key) })
  inflightDiff.set(coordinateForRead.key, read)
}

export function getChangesReadState(): ReadState { return snapshot() }

export function resetChangesReads(): void {
  state = { connection: appStore.getSnapshot().connection.generation, summary: new Map(), diff: new Map() }
  inflightSummary.clear()
  inflightDiff.clear()
}
