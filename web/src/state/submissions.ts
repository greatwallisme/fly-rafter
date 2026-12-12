/** Pre-admission submission echo, held only until the host projection admits its requestId. */

import { useSyncExternalStore } from 'react'
import type { DraftAttachment } from '../api/drafts.ts'

export type PendingSubmissionAttachment =
  | { readonly type: 'image', readonly value: { readonly previewUrl: string } }
  | { readonly type: 'file', readonly value: { readonly attachmentId: string, readonly name: string, readonly bytes: number } }

export interface PendingSubmission {
  readonly sessionId: string
  readonly requestId: string
  readonly text: string
  readonly placement: 'transcript' | 'queued'
  readonly attachments: readonly PendingSubmissionAttachment[]
  readonly drafts: readonly DraftAttachment[]
}

let values: readonly PendingSubmission[] = []
const listeners = new Set<() => void>()

function notify(): void {
  sessionCache.clear()
  for (const listener of listeners) listener()
}
const sessionCache = new Map<string, readonly PendingSubmission[]>()

export function replacePendingSubmission(
  previous: PendingSubmission,
  next: PendingSubmission | undefined,
): void {

  if (next !== undefined && values.includes(next)) return
  if (next === undefined && !values.includes(previous)) return
  const existing = values.includes(previous)
  if (!existing && next === undefined) return
  values = values.filter((item) => item !== previous)
  if (next !== undefined) values = [...values, next]
  notify()
}

export function pendingFor(sessionId: string): readonly PendingSubmission[] {
  let snapshot = sessionCache.get(sessionId)
  if (snapshot === undefined) {
    snapshot = values.filter((item) => item.sessionId === sessionId)
    sessionCache.set(sessionId, snapshot)
  }
  return snapshot
}

export function usePendingSubmissions(sessionId: string | undefined): readonly PendingSubmission[] {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener)
      return () => { listeners.delete(listener) }
    },
    () => sessionId === undefined ? EMPTY : pendingFor(sessionId),
  )
}

const EMPTY: readonly PendingSubmission[] = []
