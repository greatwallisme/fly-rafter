/** The `userQuestions/attachWait` opener (the dsh
 * `remote.userQuestions.attachWait` twin over fr's mux).
 *
 * One foreground wait's opening frame carries `remainingMs` (epoch-relative
 * milliseconds until the deadline the host registered); the stream then holds
 * the claim open. The composer reads the opening frame to derive its Client
 * deadline (the dsh `Date.now() + remainingMs`); no wait is live for a blocking
 * call and the stream ends immediately with zero frames. */

import type { RemoteStreamMuxClient } from '../transport/index.ts'

/** Read the opening wait frame's `remainingMs` (absent when no wait is live). */
function remainingMsOf(value: unknown): number | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const raw = (value as Record<string, unknown>).remainingMs
  return typeof raw === 'number' && Number.isFinite(raw) ? raw : undefined
}

/** Open the foreground wait for one call and resolve its first frame's
 * `remainingMs`, or undefined when the wait is not live (a blocking call). The
 * stream is cancelled once the opening frame is read (the claim's lifetime is
 * closed by the answer, not by this reader). */
export async function attachWaitRemainingMs(
  mux: RemoteStreamMuxClient,
  agentId: string,
  callId: string,
  signal: AbortSignal,
): Promise<number | undefined> {
  const controller = new AbortController()
  const onAbort = (): void => { controller.abort() }
  signal.addEventListener('abort', onAbort, { once: true })
  try {
    const stream = mux.open('userQuestions/attachWait', { args: { agentId, callId } }, controller.signal)
    const first = await stream.next()
    // Closing the iterator releases the logical stream (the claim stays with
    // the answerer's own poll; this reader only seeds the countdown).
    void stream.return(undefined)
    return first.done === true ? undefined : remainingMsOf(first.value)
  } catch {
    return undefined
  } finally {
    signal.removeEventListener('abort', onAbort)
  }
}