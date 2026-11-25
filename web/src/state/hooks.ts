/** The React binding hooks over the app store (useSyncExternalStore; no
 * state library). */

import { useSyncExternalStore } from 'react'
import type { JSX } from 'react'
import { appStore, type AppState } from './app-store.ts'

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

/** Type helper for components: JSX.Element re-export (explicit import rule). */
export type { JSX }
