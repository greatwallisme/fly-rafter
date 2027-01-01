/** The Web recovery card's Host-view subscription (the dsh
 * `session-auto-resume` browser half): follow `sessionAutoResume/watch`,
 * hide the card while no stream delivers a view, and reopen a stream that
 * failed terminally after a backoff that starts at one second and doubles up
 * to thirty seconds. */

import { useCallback, useEffect, useState, type MutableRefObject } from 'react'
import type { SessionAutoResumeDecision, SessionAutoResumeView } from '../api/session-auto-resume.ts'
import type { WebClient } from '../api/index.ts'

/** First delay before reopening a stream that failed terminally; each
 * further failure doubles it. */
export const AUTO_RESUME_RETRY_BASE_MS = 1_000
/** Longest delay between reopening attempts. */
export const AUTO_RESUME_RETRY_MAX_MS = 30_000

/** What the hook needs from the assembled client. */
export interface UseAutoResumeInput {
  readonly clientRef: MutableRefObject<WebClient | undefined>
  readonly created: boolean
  readonly connected: boolean
}

/** The view and the decision callback the recovery card renders. */
export interface UseAutoResumeResult {
  readonly autoResumeView: SessionAutoResumeView | null
  readonly autoResumeDecide: (decision: SessionAutoResumeDecision) => Promise<boolean>
}

/** Follows the Host view while the connection is live. */
export function useAutoResume(input: UseAutoResumeInput): UseAutoResumeResult {
  const { clientRef, created, connected } = input
  const [view, setView] = useState<SessionAutoResumeView | null>(null)

  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined || !connected) return
    let stopped = false
    let active: AbortController | undefined
    let timer: ReturnType<typeof setTimeout> | undefined
    let failures = 0
    const open = async (): Promise<void> => {
      const current = clientRef.current
      if (stopped || current === undefined) return
      const controller = new AbortController()
      active = controller
      try {
        for await (const frame of current.sessionAutoResume.watch(controller.signal)) {
          if (stopped) return
          failures = 0
          setView(frame)
        }
      } catch (error) {
        if (!stopped && !controller.signal.aborted) {
          console.info('session-auto-resume: view stream stopped; reopening it', error)
        }
      }
      if (stopped) return
      setView(null)
      const delay = Math.min(AUTO_RESUME_RETRY_MAX_MS, AUTO_RESUME_RETRY_BASE_MS * 2 ** failures)
      failures += 1
      timer = setTimeout(() => { void open() }, delay)
    }
    void open()
    return () => {
      stopped = true
      clearTimeout(timer)
      active?.abort()
      setView(null)
    }
  }, [clientRef, created, connected])

  // The view stream publishes the decision's effect; a unary result could
  // arrive after newer frames.
  const decide = useCallback(async (decision: SessionAutoResumeDecision): Promise<boolean> => {
    const client = clientRef.current
    if (client === undefined) return false
    try {
      await client.sessionAutoResume.decide(decision)
      return true
    } catch (error) {
      console.warn('session-auto-resume: decision failed; the card enables its controls again', error)
      return false
    }
  }, [clientRef])

  return { autoResumeView: view, autoResumeDecide: decide }
}
