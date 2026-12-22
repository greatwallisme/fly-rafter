/** The message-feedback controller contract (W5-e-3; the web gate owns the
 * TS face — `scripts/checks/check-web.sh` vitest).
 *
 * The controller is the dsh `ui-message-feedback/client/controller.ts`
 * transcription, so these tests pin the behaviors that transcript implies:
 * one seed read seeds every control, mutations serialize, a version conflict
 * reconciles from the failure's `current` item, and the failure copy is the
 * dsh `describe` vocabulary. The RPC caller is a scripted double (no fetch).
 */

import { describe, expect, it } from 'vitest'
import { MessageFeedbackController } from '../../src/api/feedback-controller.ts'
import {
  FEEDBACK_CATEGORIES,
  FEEDBACK_CATEGORY_LABELS,
  describeFeedbackCode,
} from '../../src/api/feedback.ts'
import type { RpcCaller } from '../../src/transport/rpc.ts'

/** One recorded rpc call. */
interface Call {
  readonly channel: string
  readonly endpoint: string
  /** The `{args}` wrapper `callApi` posts; the body rides under `args`. */
  readonly payload: Record<string, unknown>
}

/** The `args` document one call posted. */
function argsOf(call: Call): Record<string, unknown> {
  return (call.payload.args ?? {}) as Record<string, unknown>
}

/** A scripted rpc double: one business envelope per call, in call order. The
 * fr feedback adapter carries every business refusal on the OK channel (the
 * `RpcResult::Ok(value)` value form), so a step returns the business envelope
 * and this wraps it in the transport's `{ok:true, value}` envelope — exactly
 * what `callApi`'s `unwrap` receives. A step that returns a transport failure
 * is modelled by throwing. */
function scriptedRpc(script: ReadonlyArray<(call: Call) => unknown>): { readonly rpc: RpcCaller, readonly calls: Call[] } {
  const calls: Call[] = []
  let index = 0
  const rpc: RpcCaller = {
    call: async (channel, endpoint, payload) => {
      const call: Call = {
        channel,
        endpoint,
        payload: payload as Record<string, unknown>,
      }
      calls.push(call)
      const step = script.at(index)
      index += 1
      if (step === undefined) throw new Error(`scripted rpc ran out (call ${String(calls.length)}: ${endpoint})`)
      const business = step(call)
      if (business instanceof Error) throw business
      return { ok: true, value: business }
    },
  }
  return { rpc, calls }
}

const ITEM = {
  messageId: 'm1',
  rating: 'positive',
  version: 'v-1',
  createdAt: 1_000,
  updatedAt: 1_000,
} as const

describe('feedback controller contract (REQ-FR-WEB-W5E3)', () => {
  it('seeds_once_and_serves_the_folded_items', async () => {
    const { rpc, calls } = scriptedRpc([
      () => ({ ok: true, value: { items: [ITEM] } }),
    ])
    const controller = new MessageFeedbackController(rpc, 's1')
    const loaded = await controller.ensure()
    expect(loaded).toEqual({ ok: true })
    expect(controller.getSnapshot().status).toBe('ready')
    expect(controller.getSnapshot().items.get('m1')?.rating).toBe('positive')
    // A second ensure is a no-op once ready (one list read total).
    await controller.ensure()
    expect(calls.filter((call) => call.endpoint === 'messageFeedback/list')).toHaveLength(1)
    expect(argsOf(calls[0]!)).toEqual({ sessionId: 's1' })
  })

  it('puts_the_observed_version_and_reconciles_a_conflict_from_the_current_item', async () => {
    const authoritative = { ...ITEM, rating: 'negative', version: 'v-2' }
    const { rpc, calls } = scriptedRpc([
      () => ({ ok: true, value: { items: [ITEM] } }),
      () => ({ ok: false, error: { code: 'version-conflict', current: authoritative } }),
    ])
    const controller = new MessageFeedbackController(rpc, 's1')
    const result = await controller.rate('m1', 'negative')
    expect(result.ok).toBe(false)
    if (result.ok) throw new Error('expected a failure')
    expect(result.error.code).toBe('version-conflict')
    // The put carried the observed version (not null, an item existed).
    const put = calls.find((call) => call.endpoint === 'messageFeedback/put')
    expect(argsOf(put!).ifVersion).toBe('v-1')
    // The conflict's `current` item replaced the stored one.
    expect(controller.getSnapshot().items.get('m1')?.version).toBe('v-2')
    expect(controller.getSnapshot().items.get('m1')?.rating).toBe('negative')
  })

  it('sends_a_null_version_for_the_first_rating', async () => {
    const created = { ...ITEM, version: 'v-9' }
    const { rpc, calls } = scriptedRpc([
      () => ({ ok: true, value: { items: [] } }),
      () => ({ ok: true, value: created }),
    ])
    const controller = new MessageFeedbackController(rpc, 's1')
    const result = await controller.rate('m1', 'positive', { text: 'ok', category: 'task-result' })
    expect(result).toEqual({ ok: true })
    const put = calls.find((call) => call.endpoint === 'messageFeedback/put')
    expect(argsOf(put!).ifVersion).toBeNull()
    expect(argsOf(put!).note).toBe('ok')
    expect(argsOf(put!).category).toBe('task-result')
    expect(controller.getSnapshot().items.get('m1')?.version).toBe('v-9')
  })

  it('retracts_a_matching_rating_and_is_a_noop_when_it_differs', async () => {
    const { rpc, calls } = scriptedRpc([
      () => ({ ok: true, value: { items: [ITEM] } }),
      () => ({ ok: true, value: { absent: true } }),
    ])
    const controller = new MessageFeedbackController(rpc, 's1')
    // The stored rating is positive; retracting the negative is a no-op.
    const noop = await controller.retract('m1', 'negative')
    expect(noop).toEqual({ ok: true })
    expect(calls.some((call) => call.endpoint === 'messageFeedback/delete')).toBe(false)
    // Retracting the stored rating deletes and removes the item.
    await controller.retract('m1', 'positive')
    expect(controller.getSnapshot().items.has('m1')).toBe(false)
    expect(calls.some((call) => call.endpoint === 'messageFeedback/delete')).toBe(true)
  })

  it('serializes_queued_mutations_so_each_sees_the_committed_version', async () => {
    const created = { ...ITEM, version: 'v-1' }
    const replaced = { ...ITEM, rating: 'negative', version: 'v-2' }
    const { rpc, calls } = scriptedRpc([
      () => ({ ok: true, value: { items: [] } }),
      () => ({ ok: true, value: created }),
      () => ({ ok: true, value: replaced }),
    ])
    const controller = new MessageFeedbackController(rpc, 's1')
    // Fire both at once; the second must observe the first's committed
    // version rather than the cold `null`.
    const first = controller.rate('m1', 'positive')
    const second = controller.rate('m1', 'negative')
    await Promise.all([first, second])
    const puts = calls.filter((call) => call.endpoint === 'messageFeedback/put')
    expect(puts).toHaveLength(2)
    expect(argsOf(puts[0]!).ifVersion).toBeNull()
    expect(argsOf(puts[1]!).ifVersion).toBe('v-1')
  })

  it('turns_a_thrown_transport_failure_into_the_carrier_arm', async () => {
    // The rpc throws (a network failure): the mutation must settle as the
    // carrier failure branch, never reject (the caller's .then has no
    // rejection handler, so a rejection would vanish silently).
    const { rpc } = scriptedRpc([
      () => ({ ok: true, value: { items: [ITEM] } }),
      () => new Error('socket closed'),
    ])
    const controller = new MessageFeedbackController(rpc, 's1')
    const result = await controller.rate('m1', 'negative')
    expect(result.ok).toBe(false)
    if (result.ok) throw new Error('expected a failure')
    expect(result.error.code).toBe('carrier')
    expect(result.error.message).toBe('socket closed')
    // The failed mutation left the previously stored item untouched.
    expect(controller.getSnapshot().items.get('m1')?.rating).toBe('positive')
  })

  it('refuses_after_disposal', async () => {
    const { rpc } = scriptedRpc([])
    const controller = new MessageFeedbackController(rpc, 's1')
    controller.dispose()
    const result = await controller.rate('m1', 'positive')
    expect(result.ok).toBe(false)
    if (result.ok) throw new Error('expected a failure')
    expect(result.error.code).toBe('disposed')
  })

  it('pins_the_seven_durable_category_ids_and_their_labels', () => {
    expect([...FEEDBACK_CATEGORIES]).toEqual([
      'task-result',
      'instruction-following',
      'product-interaction',
      'service-stability',
      'resource-cost',
      'security-privacy-permission',
      'other',
    ])
    expect(FEEDBACK_CATEGORY_LABELS['task-result']).toBe('任务结果')
    expect(FEEDBACK_CATEGORY_LABELS['security-privacy-permission']).toBe('安全隐私与权限')
    expect(FEEDBACK_CATEGORY_LABELS.other).toBe('其他')
    // Every id has a label (no id falls through to a fabricated one).
    for (const id of FEEDBACK_CATEGORIES) expect(FEEDBACK_CATEGORY_LABELS[id]).not.toBe('')
  })

  it('pins_the_dsh_failure_code_descriptions', () => {
    expect(describeFeedbackCode('session-not-found')).toBe('this session is no longer persisted')
    expect(describeFeedbackCode('target-not-found')).toBe('this message is not a persisted assistant message')
    expect(describeFeedbackCode('version-conflict')).toBe('feedback changed elsewhere')
    expect(describeFeedbackCode('note-blank')).toBe('a note must contain a non-whitespace character')
    expect(describeFeedbackCode('note-too-large')).toBe('the note is too long')
    // An unknown code reads itself (never a fabricated description).
    expect(describeFeedbackCode('something-else')).toBe('something-else')
  })
})
