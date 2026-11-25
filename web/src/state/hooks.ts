/** The React binding hooks over the app store (useSyncExternalStore; no
 * state library). */

import { useCallback, useSyncExternalStore } from 'react'
import type { JSX } from 'react'
import { appStore, type AppState } from './app-store.ts'
import { projectionStores } from './projections.ts'

/** Bind the whole app snapshot (components re-render on any slice change). */
export function useAppState(): AppState {
  return useSyncExternalStore(
    (listener) => appStore.subscribe(listener),
    () => appStore.getSnapshot(),
  )
}

/** One projected selector hook (re-render on snapshot identity, read via selector). */
export function useAppSelector<T>(select: (state: AppState) => T): T {
  return select(useAppState())
}

/** Bind one projection key of one session (W3-c; the dsh `useProjection`
 * fifth framework hook seat): `useSyncExternalStore` over the projection
 * store's per-key face. `undefined` uniformly means capability absent —
 * no baseline or frame has carried the key yet. */
export function useProjection(sessionId: string | undefined, key: string): unknown {
  const subscribe = useCallback((listener: () => void) => {
    if (sessionId === undefined) return () => {}
    return projectionStores.store(sessionId).subscribe(listener)
  }, [sessionId])
  const getSnapshot = useCallback((): unknown => {
    if (sessionId === undefined) return undefined
    return projectionStores.store(sessionId).get(key)
  }, [sessionId, key])
  return useSyncExternalStore(subscribe, getSnapshot)
}

/** Type helper for components: JSX.Element re-export (explicit import rule). */
export type { JSX }
