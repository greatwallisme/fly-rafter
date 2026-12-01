/** The question foreground-wait wiring: `attachWaitRemainingMs` reads the
 * opening `remainingMs` from the mux stream (or undefined for a wait-less
 * call), and a carrier attached with a deadline reports a live countdown the
 * composer's header renders (the dsh `attachWait` → `PendingQuestion` chain). */

import { describe, expect, it } from 'vitest'
import { attachWaitRemainingMs } from '../../src/api/user-questions.ts'
import { PendingQuestion, createWaterfallRequest } from '../../src/components/questions/contract/slots.ts'

/** A fake mux whose `open` yields one scripted frame then ends. */
function fakeMux(frame: unknown) {
  return {
    open: async function* () { yield frame },
  } as unknown as Parameters<typeof attachWaitRemainingMs>[0]
}

describe('attachWaitRemainingMs', () => {
  it('returns the opening frame remainingMs for a live wait', async () => {
    const ms = await attachWaitRemainingMs(fakeMux({ remainingMs: 4200 }), 's1', 'c1', new AbortController().signal)
    expect(ms).toBe(4200)
  })

  it('returns undefined when the stream ends with no frame (a blocking call)', async () => {
    const empty = { open: async function* () {} } as unknown as Parameters<typeof attachWaitRemainingMs>[0]
    const ms = await attachWaitRemainingMs(empty, 's1', 'c1', new AbortController().signal)
    expect(ms).toBeUndefined()
  })
})

describe('PendingQuestion countdown (a deadline seeds the timed wait)', () => {
  it('reports a countdown once a deadline-carrying waterfall is attached', async () => {
    const carrier = new PendingQuestion('s1', [{ id: 'q', question: 'go?' }], 'c1')
    expect(carrier.snapshot().countdown).toBeUndefined()
    const channel = createWaterfallRequest(Date.now() + 5000, undefined, () => {}).channel
    carrier.attachWaterfall(channel)
    const countdown = carrier.snapshot().countdown
    expect(countdown).toBeDefined()
    expect(countdown?.running).toBe(true)
    expect(countdown?.remainingMs ?? 0).toBeGreaterThan(0)
  })
})
