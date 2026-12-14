import { useSyncExternalStore } from 'react'

export interface ReviewViewState {
  readonly index: number
  readonly split: boolean
  readonly wrap: boolean
}

/** Tab-scoped selection and display preferences survive right-dock off-screen mounts, not reloads. */
export class ReviewViewStore {
  private state: ReviewViewState
  private listeners = new Set<() => void>()

  constructor(index: number) {
    this.state = { index, split: true, wrap: false }
  }

  getSnapshot = (): ReviewViewState => this.state
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => { this.listeners.delete(listener) }
  }

  update(patch: Partial<ReviewViewState>): void {
    this.state = { ...this.state, ...patch }
    for (const listener of this.listeners) listener()
  }
}

const tabs = new Map<string, ReviewViewStore>()

/** One stable store for a tab id; a tab restored from off-screen resumes its chosen file. */
export function reviewViewStore(key: string, initialIndex: number): ReviewViewStore {
  const existing = tabs.get(key)
  if (existing !== undefined) return existing
  const created = new ReviewViewStore(initialIndex)
  tabs.set(key, created)
  return created
}

/** The tab lifetime, not merely a CSS-hidden mount, is the cleanup boundary. */
export function forgetReviewView(key: string): void {
  tabs.delete(key)
}

/** Reactive view selection, separate from remote summary/diff state. */
export function useReviewView(key: string, initialIndex: number): { readonly value: ReviewViewState; readonly update: (patch: Partial<ReviewViewState>) => void } {
  const store = reviewViewStore(key, initialIndex)
  const value = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot)
  return { value, update: patch => { store.update(patch) } }
}
