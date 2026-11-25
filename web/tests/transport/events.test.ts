import { describe, expect, it, vi } from 'vitest'
import {
  ClientRemoteEvents,
  parseRemoteEventFrame,
  parseRemoteEventReady,
  projectRemoteEventRejection,
  REMOTE_EVENT_RESULT_ENDPOINT,
  REMOTE_EVENT_STREAM_ENDPOINT,
  REMOTE_EVENT_STREAM_PAYLOAD,
} from '../../src/transport/index.ts'
import { loadEventsFrames, loadUnaryEnvelope } from '../../src/transport/fixtures.ts'
import type { RpcCaller } from '../../src/transport/api-types.ts'
import type { WaterfallDelivery } from '../../src/transport/events.ts'

const fixture = loadEventsFrames()
const unary = loadUnaryEnvelope()

/** Scripted stream opener: yields the queued raw wire values, then stays pending.
 * The values must be the RAW fixture frames — `pumpEvents` parses them itself. */
function scriptedOpener(values: unknown[], hang = true) {
  let index = 0
  let fail: ((error: unknown) => void) | undefined
  const opener = (_endpoint: string, _payload: unknown, signal: AbortSignal): AsyncIterable<unknown> => ({
    [Symbol.asyncIterator]() {
      return {
        async next(): Promise<IteratorResult<unknown>> {
          if (index < values.length) {
            const value = values[index]
            index += 1
            return { value, done: false }
          }
          if (!hang) return { value: undefined, done: true }
          return new Promise((_resolve, reject) => {
            fail = (error: unknown) => { reject(error) }
            signal.addEventListener('abort', () => { reject(signal.reason) }, { once: true })
          })
        },
        async throw(error?: unknown): Promise<never> {
          fail?.(error)
          throw error
        },
      }
    },
  })
  opener.end = (): void => {
    hang = false
    fail?.(new Error('stream advanced past end'))
  }
  return opener as typeof opener & { end(): void }
}

/** Recording rpc double echoing the correlation-free result envelope. */
function recordingRpc(): RpcCaller & { readonly results: Array<Record<string, unknown>> } {
  const results: Array<Record<string, unknown>> = []
  const caller: RpcCaller = {
    async call(channel, endpoint, payload) {
      results.push({ channel, endpoint, payload: payload as Record<string, unknown> })
      const args = (payload as { args?: { outcome?: { kind?: string } } }).args
      // A `next` outcome is accepted; `rejected` mirrors the error envelope.
      if (args?.outcome?.kind === 'rejected') {
        return { ok: false, error: { code: 'gateway/bad-request', message: 'rejected outcome', details: {} } }
      }
      return { ok: true, value: null }
    },
  }
  return Object.assign(caller, { results })
}

describe('$events generation contract (REQ-FR-WEB-TRANSPORT-4)', () => {
  it('pins_the_stream_endpoint_and_payload_from_the_fixture', () => {
    expect(REMOTE_EVENT_STREAM_ENDPOINT).toBe(fixture.streamEndpoint)
    expect(REMOTE_EVENT_STREAM_PAYLOAD).toEqual(fixture.streamPayload)
    expect(REMOTE_EVENT_RESULT_ENDPOINT).toBe(fixture.resultEndpoint)
  })

  it('validates_the_ready_frame_against_every_fixture_sample', () => {
    const ready = parseRemoteEventReady(fixture.ready.valid)
    expect(ready.clientId).toBe('evt-client-1')
    expect(ready.host.home).toBe('/home/greatwallisme')
    for (const [name, invalid] of Object.entries(fixture.ready.invalid)) {
      expect(() => parseRemoteEventReady(invalid), `ready.invalid.${name}`).toThrow(TypeError)
    }
  })

  it('validates_the_three_frame_kinds_against_the_fixture', () => {
    expect(parseRemoteEventFrame(fixture.emit.valid)).toEqual({ type: 'emit', event: 'api-session/status', args: [{ sessionId: 's-1', status: 'running' }] })
    expect(parseRemoteEventFrame(fixture.waterfall.valid)).toEqual({
      type: 'waterfall',
      event: 'approval/request',
      eventId: 'evt-9',
      agentId: 'agent-1',
      request: { tool: 'shell', params: { cmd: 'ls' } },
    })
    expect(parseRemoteEventFrame(fixture.cancel.valid)).toEqual({ type: 'cancel', eventId: 'evt-9' })
    const allInvalid: Array<[string, unknown]> = [
      ...Object.entries(fixture.emit.invalid),
      ...Object.entries(fixture.waterfall.invalid),
      ...Object.entries(fixture.cancel.invalid),
    ]
    for (const [name, invalid] of allInvalid) {
      expect(() => parseRemoteEventFrame(invalid), `frame invalid: ${name}`).toThrow(TypeError)
    }
  })

  it('delivers_emit_frames_to_subscribers_with_listener_isolation', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([
      fixture.ready.valid,
      fixture.emit.valid,
    ])
    const client = new ClientRemoteEvents(rpc, opener)
    const seen: Array<unknown[]> = []
    const thrown: string[] = []
    client.subscribe('api-session/status', (...args: unknown[]) => { seen.push(args) })
    client.subscribe('api-session/status', () => { throw new Error('listener exploded') })
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})
    const generation = client.generationSource(new AbortController().signal, () => {})
    await vi.advanceTimersByTimeAsync(10)
    expect(seen).toEqual([[{ sessionId: 's-1', status: 'running' }]])
    expect(errorSpy).toHaveBeenCalled()
    expect(rpc.results).toEqual([])
    void thrown
    errorSpy.mockRestore()
    vi.useRealTimers()
    void generation
  })

  it('answers_waterfalls_through_the_events_result_rpc_with_exact_outcomes', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([
      fixture.ready.valid,
      fixture.waterfall.valid,
    ])
    const client = new ClientRemoteEvents(rpc, opener)
    let delivered: { reply: (outcome: Parameters<WaterfallDelivery['reply']>[0]) => void, request: unknown } | undefined
    client.setWaterfallAnswerer((delivery) => {
      delivered = delivery
    })
    const generation = client.generationSource(new AbortController().signal, () => {})
    void generation
    await vi.advanceTimersByTimeAsync(10)
    expect(delivered).toBeDefined()
    expect((delivered?.request as Record<string, unknown>).tool).toBe('shell')
    expect(delivered?.request).not.toHaveProperty('agent')
    expect(delivered?.request).not.toHaveProperty('signal')
    // outcome = result with a value: the fixture wire shape goes out verbatim.
    delivered?.reply({ kind: 'result', value: { decision: 'allow' } })
    await vi.advanceTimersByTimeAsync(10)
    expect(rpc.results).toHaveLength(1)
    const result = rpc.results[0] as { channel: string, endpoint: string, payload: { args: Record<string, unknown> } }
    expect(result.channel).toBe('/api')
    expect(result.endpoint).toBe('$events/result')
    expect(result.payload.args).toEqual({
      clientId: 'evt-client-1',
      eventId: 'evt-9',
      outcome: fixture.outcomeShapes.resultWithValue,
    })
    vi.useRealTimers()
  })

  it('posts_a_bare_result_when_the_listener_value_is_undefined', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([
      fixture.ready.valid,
      fixture.waterfall.valid,
    ])
    const client = new ClientRemoteEvents(rpc, opener)
    client.setWaterfallAnswerer((delivery) => {
      delivery.reply({ kind: 'result' })
    })
    void client.generationSource(new AbortController().signal, () => {})
    await vi.advanceTimersByTimeAsync(20)
    const args = (rpc.results[0] as { payload: { args: { outcome: Record<string, unknown> } } }).payload.args.outcome
    expect(args).toEqual(fixture.outcomeShapes.resultBare)
    vi.useRealTimers()
  })

  it('surfaces_a_rejected_outcome_and_lets_the_http_failure_throw', async () => {
    vi.useFakeTimers()
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {})
    const rpc = recordingRpc()
    const opener = scriptedOpener([
      fixture.ready.valid,
      fixture.waterfall.valid,
    ])
    const client = new ClientRemoteEvents(rpc, opener)
    client.setWaterfallAnswerer((delivery) => {
      delivery.reply({ kind: 'rejected', error: { name: 'Error', message: 'user declined', code: 'approval/declined', details: { hint: 'no' } } })
    })
    const generation = client.generationSource(new AbortController().signal, () => {})
    // Attach the rejection handler BEFORE the timer advance: the generation
    // rejects inside the advance window and node flags an unhandled rejection
    // if the handler attaches only after that window.
    const generationOutcome = Promise.race([
      generation.then(
        () => ({ kind: 'resolved' as const, error: undefined as unknown as Error }),
        (error: unknown) => ({ kind: 'rejected' as const, error: error as Error }),
      ),
    ])
    await vi.advanceTimersByTimeAsync(20)
    const args = (rpc.results[0] as { payload: { args: { outcome: Record<string, unknown> } } }).payload.args.outcome
    expect(args).toEqual(fixture.outcomeShapes.rejected)
    // The RPC answered !ok: the delivery task rejects and the generation fails.
    const outcome: Error = await Promise.race([
      generationOutcome.then(value => (value.kind === 'rejected' ? value.error : new Error('resolved'))),
      vi.advanceTimersByTimeAsync(20).then(() => new Error('hang')),
    ])
    expect(outcome.message).toBe('rejected outcome')
    errorSpy.mockRestore()
    vi.useRealTimers()
  })

  it('aborts_a_pending_waterfall_on_its_cancel_frame', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([
      fixture.ready.valid,
      fixture.waterfall.valid,
      fixture.cancel.valid,
    ])
    const client = new ClientRemoteEvents(rpc, opener)
    let aborted = false
    client.setWaterfallAnswerer((delivery) => {
      delivery.signal.addEventListener('abort', () => { aborted = true }, { once: true })
    })
    void client.generationSource(new AbortController().signal, () => {})
    await vi.advanceTimersByTimeAsync(20)
    expect(aborted).toBe(true)
    expect(rpc.results).toEqual([])
    vi.useRealTimers()
  })

  it('treats_a_natural_stream_end_as_a_generation_failure', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([fixture.ready.valid])
    const client = new ClientRemoteEvents(rpc, opener)
    const signal = new AbortController().signal
    const generation = client.generationSource(signal, () => {})
    opener.end()
    const outcome = await Promise.race([
      generation.then(() => 'resolved' as const, (error: unknown) => error as Error),
      vi.advanceTimersByTimeAsync(20).then(() => 'hang' as const),
    ])
    expect(outcome).toBeInstanceOf(Error)
    expect((outcome as Error).message).toContain('ended unexpectedly')
    vi.useRealTimers()
  })

  it('fails_the_generation_when_the_first_frame_is_not_ready', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([fixture.ready.invalid.notReady])
    const client = new ClientRemoteEvents(rpc, opener)
    let readyCalled = false
    const generation = client.generationSource(new AbortController().signal, () => {
      readyCalled = true
    })
    const outcome = await Promise.race([
      generation.then(() => 'resolved' as const, (error: unknown) => error as Error),
      vi.advanceTimersByTimeAsync(20).then(() => 'hang' as const),
    ])
    expect(readyCalled).toBe(false)
    expect(outcome).toBeInstanceOf(TypeError)
    vi.useRealTimers()
  })

  it('returns_normally_when_the_generation_signal_aborts', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([fixture.ready.valid])
    const client = new ClientRemoteEvents(rpc, opener)
    const controller = new AbortController()
    const generation = client.generationSource(controller.signal, () => {})
    // Flush one timer turn so the source is parked on its hang read before the
    // abort fires (the ready frame travels through microtasks first).
    await vi.advanceTimersByTimeAsync(1)
    controller.abort()
    const outcome = await Promise.race([
      generation.then(() => 'resolved' as const, (error: unknown) => error as Error),
      vi.advanceTimersByTimeAsync(50).then(() => 'hang' as const),
    ])
    expect(outcome).toBe('resolved')
    vi.useRealTimers()
  })

  it('dispose_withdraws_the_generation_source_so_the_ladder_cannot_rerun_it', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([fixture.ready.valid])
    const client = new ClientRemoteEvents(rpc, opener)
    const controller = new AbortController()
    const first = client.generationSource(controller.signal, () => {})
    // Flush so the source parks on its hang read, then withdraw.
    await vi.advanceTimersByTimeAsync(1)
    const disposed = client.dispose()
    controller.abort()
    await Promise.race([first, vi.advanceTimersByTimeAsync(20)])
    await disposed
    // A later runGeneration on the withdrawn client returns (settles) without
    // touching the opener — no ready report, no stream.
    let readyCalled = false
    const later = client.generationSource(controller.signal, () => { readyCalled = true })
    const outcome = await Promise.race([
      later.then(() => 'resolved' as const, () => 'rejected' as const),
      vi.advanceTimersByTimeAsync(20).then(() => 'hang' as const),
    ])
    expect(outcome).toBe('resolved')
    expect(readyCalled).toBe(false)
    vi.useRealTimers()
  })

  it('replacing_the_answerer_settles_its_unreplied_deliveries_as_rejected', async () => {
    vi.useFakeTimers()
    const rpc = recordingRpc()
    const opener = scriptedOpener([
      fixture.ready.valid,
      fixture.waterfall.valid,
    ])
    const client = new ClientRemoteEvents(rpc, opener)
    let capturedReply: ((outcome: Parameters<WaterfallDelivery['reply']>[0]) => void) | undefined
    client.setWaterfallAnswerer((delivery) => {
      // The old answerer captures the delivery and never replies.
      capturedReply = delivery.reply
    })
    const generationOutcome = Promise.race([
      client.generationSource(new AbortController().signal, () => {}).then(
        () => ({ kind: 'resolved' as const, error: undefined as unknown as Error }),
        (error: unknown) => ({ kind: 'rejected' as const, error: error as Error }),
      ),
    ])
    await vi.advanceTimersByTimeAsync(5)
    expect(capturedReply).toBeDefined()
    // Replacing the answerer settles the stale delivery (delegate semantics).
    client.setWaterfallAnswerer((delivery) => {
      delivery.reply({ kind: 'result', value: { decision: 'deny' } })
    })
    await vi.advanceTimersByTimeAsync(10)
    // The stale delivery settled as a rejected outcome — the RPC shows it
    // (the answer() result path unwraps outcome to the wire shape directly).
    expect(rpc.results).toHaveLength(1)
    const args = rpc.results[0] as { payload: { args: Record<string, unknown> } }
    expect(args.payload.args).toEqual({
      clientId: 'evt-client-1',
      eventId: 'evt-9',
      outcome: { kind: 'rejected', error: { name: 'Error', message: 'client api: Remote event answerer was replaced' } },
    })
    void generationOutcome
    vi.useRealTimers()
  })

  it('projects_rejections_to_the_wire_safe_fields', () => {
    const rejection = projectRemoteEventRejection(Object.assign(new Error('declined'), { code: 'approval/declined', details: { hint: 'no' } }))
    expect(rejection.name).toBe('Error')
    expect(rejection.message).toBe('declined')
    expect(rejection.code).toBe('approval/declined')
    expect(rejection.details).toEqual({ hint: 'no' })
    expect(projectRemoteEventRejection('plain string').name).toBe('Error')
    expect(projectRemoteEventRejection('plain string').message).toBe('plain string')
  })

  it('keeps_the_unary_fixture_route_example_for_the_result_call', () => {
    const example = unary.routeExamples.find(entry => entry.endpoint === '$events/result')
    expect(example).toEqual({ channel: '/api', endpoint: '$events/result', route: 'api/$events/result' })
  })
})
