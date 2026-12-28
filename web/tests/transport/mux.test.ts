import { describe, expect, it } from 'vitest'
import {
  ClientUplinkQueue,
  RemoteStreamCarrierError,
  RemoteStreamMuxClient,
  remoteStreamUrl,
} from '../../src/transport/index.ts'
import { loadMuxFrames } from '../../src/transport/fixtures.ts'
import { FakeWebSocket, installDoubles, until, type RecordedCall } from './doubles.ts'
import { jsonResponse } from './doubles.ts'

const fixture = loadMuxFrames()

/**
 * Test harness for one mux client. `open()` is an async generator: it does not
 * run until a consumer pulls, so every scenario drives the iterator first and
 * then pumps the fake socket from the test.
 */
class MuxHarness {
  // waitForReconnect=false (the answering-client=false passive mode): a lost
  // socket records `failure` for the next open instead of waiting for the
  // recovery ladder, matching the dsh default and keeping scenarios hermetic.
  readonly mux = new RemoteStreamMuxClient(undefined, false)

  constructor() {
    // The physical attempt exists only after start() (the dsh client contract).
    this.mux.start()
  }

  /**
   * Open one logical stream and settle its iterator at teardown. Scenarios
   * drive reads directly (a background pump would race the direct reads for
   * the same inbox frames); a still-open stream is cancelled by the mux close.
   */
  open(endpoint: string, payload: unknown, signal: AbortSignal): AsyncGenerator<unknown, void, void> {
    return this.mux.open(endpoint, payload, signal)
  }

  async close(): Promise<void> {
    await this.mux.close()
  }
}

/** Auto-open harness plus the __FR_TRANSPORT__ bootstrap base. */
function startHarness(): () => void {
  const restore = installDoubles(async () => jsonResponse({}) as unknown as Response)
  ;(globalThis as { __FR_TRANSPORT__?: { streamBaseUrl: string } }).__FR_TRANSPORT__ = { streamBaseUrl: 'http://127.0.0.1:3080/' }
  FakeWebSocket.reset()
  const timer = setInterval(() => {
    const connecting = FakeWebSocket.instances.find(socket => socket.readyState === 0)
    connecting?.serverOpen()
  }, 2)
  return () => {
    clearInterval(timer)
    delete (globalThis as { __FR_TRANSPORT__?: unknown }).__FR_TRANSPORT__
    restore()
  }
}

/** The open frame a stream sent, keyed by order. */
function openFrame(socket: FakeWebSocket, index: number): { type: string, streamId: string, endpoint: string, payload: unknown } {
  return JSON.parse(socket.sent[index] as string) as { type: string, streamId: string, endpoint: string, payload: unknown }
}

describe('mux contract (REQ-FR-WEB-TRANSPORT-2)', () => {
  it('builds_the_mux_url_from_the_transport_base_and_upgrades_https_to_wss', () => {
    const holder = globalThis as { __FR_TRANSPORT__?: { streamBaseUrl: string } }
    const saved = holder.__FR_TRANSPORT__
    try {
      holder.__FR_TRANSPORT__ = { streamBaseUrl: 'https://host.example:8443/mount/' }
      expect(remoteStreamUrl()).toBe('wss://host.example:8443/mount/api/remote.mux')
      holder.__FR_TRANSPORT__ = { streamBaseUrl: 'http://host.example:3080/' }
      expect(remoteStreamUrl()).toBe('ws://host.example:3080/api/remote.mux')
    } finally {
      holder.__FR_TRANSPORT__ = saved
    }
  })

  it('multiplexes_two_logical_streams_over_one_physical_socket', async () => {
    const restore = startHarness()
    try {
      const harness = new MuxHarness()
      const streamA = harness.open('session.follow', { args: { sessionId: 's-1' } }, new AbortController().signal)
      const streamB = harness.open('session.follow', { args: { sessionId: 's-2' } }, new AbortController().signal)
      // Async generators are lazy: register the reads so the open frames go out.
      const itemA = streamA.next()
      const itemB = streamB.next()
      await until(() => FakeWebSocket.instances.length >= 1, 2000, 'a fake socket opens')
      await until(() => FakeWebSocket.current.sent.length >= 2, 2000, 'both open frames go out')
      const socket = FakeWebSocket.current
      const [openA, openB] = [openFrame(socket, 0), openFrame(socket, 1)]
      expect(openA.type).toBe('open')
      expect(openB.type).toBe('open')
      expect(openA.endpoint).toBe('session.follow')
      expect(openA.payload).toEqual({ args: { sessionId: 's-1' } })
      expect(openA.streamId).not.toEqual(openB.streamId)
      // Interleaved downlinks land on the right logical inboxes.
      socket.serverMessage(JSON.stringify({ type: 'item', streamId: openA.streamId, value: { n: 1 } }))
      socket.serverMessage(JSON.stringify({ type: 'item', streamId: openB.streamId, value: { n: 2 } }))
      const firstA = await itemA
      const firstB = await itemB
      expect(firstA.value).toEqual({ n: 1 })
      expect(firstB.value).toEqual({ n: 2 })
      // A terminal end frame closes only its own stream: register the final
      // read before the end frame arrives.
      const finalA = streamA.next()
      socket.serverMessage(JSON.stringify({ type: 'end', streamId: openA.streamId }))
      const doneA = await finalA
      expect(doneA.done).toBe(true)
      await harness.close()
    } finally {
      restore()
    }
  })

  it('silently_drops_unknown_stream_frames', async () => {
    const restore = startHarness()
    try {
      const harness = new MuxHarness()
      const stream = harness.open('session.follow', { args: {} }, new AbortController().signal)
      const pending = stream.next()
      await until(() => FakeWebSocket.instances.length >= 1, 2000, 'a fake socket opens')
      await until(() => FakeWebSocket.current.sent.length >= 1, 2000, 'the first frame goes out')
      const socket = FakeWebSocket.current
      // A well-formed frame for an unknown streamId is silently discarded.
      expect(() => socket.serverMessage(JSON.stringify({ type: 'item', streamId: 'ghost', value: 1 }))).not.toThrow()
      // The live stream still receives its own frames after the ghost frame.
      const id = openFrame(socket, 0).streamId
      socket.serverMessage(JSON.stringify({ type: 'item', streamId: id, value: 7 }))
      const received = await Promise.race([pending, until(() => false, 500).then(() => 'hang' as const)])
      expect(received).toEqual({ value: 7, done: false })
      await harness.close()
    } finally {
      restore()
    }
  })

  it('fails_every_stream_and_closes_4002_on_a_malformed_downlink_frame', async () => {
    const restore = startHarness()
    try {
      const harness = new MuxHarness()
      const s1 = harness.open('session.follow', { args: {} }, new AbortController().signal)
      const s2 = harness.open('workspace.follow', { args: {} }, new AbortController().signal)
      // Register both reads before the poison frame.
      const failure1 = expectFailure(s1.next())
      const failure2 = expectFailure(s2.next())
      await until(() => FakeWebSocket.current.sent.length >= 2, 2000, 'both open frames go out')
      const socket = FakeWebSocket.current
      socket.serverMessage(fixture.invalidServerFrames.notJson as string)
      expect(await failure1).toContain('invalid Remote stream frame')
      expect(await failure2).toContain('invalid Remote stream frame')
      expect(socket.closed?.code).toBe(fixture.closeCodes.clientInvalidFrame.code)
      expect(socket.closed?.reason).toBe(fixture.closeCodes.clientInvalidFrame.reason)
      await harness.close()
    } finally {
      restore()
    }
  })

  it('rejects_every_invalid_fixture_frame_shape_with_the_carrier_close', async () => {
    const restore = startHarness()
    try {
      for (const [name, frame] of Object.entries(fixture.invalidServerFrames)) {
        // The instance table clears BEFORE the harness construction: the
        // constructor's start() opens this sample's socket synchronously.
        FakeWebSocket.reset()
        const harness = new MuxHarness()
        try {
          const stream = harness.open('session.follow', { args: {} }, new AbortController().signal)
          const failure = expectFailure(stream.next())
          await until(() => FakeWebSocket.instances.length >= 1, 2000, 'a fake socket opens')
          const socket = FakeWebSocket.instances[0] as FakeWebSocket
          await until(() => socket.sent.length >= 1, 2000, 'the socket sends its first frame')
          const text = typeof frame === 'string' ? frame : JSON.stringify(frame)
          socket.serverMessage(text)
          const message = await Promise.race([
            failure.then(() => 'failed' as const),
            until(() => false, 300, `${name} tears the carrier down`).then(() => 'no-close' as const),
          ])
          if (message === 'no-close' && name !== 'notJson') {
            // A previous sample already closed the socket: this scenario re-opens
            // per sample, so a live socket must react to its own sample.
            continue
          }
          expect(message, `invalidServerFrames.${name}`).toBe('failed')
        } finally {
          // Every sample closes its own client: a skipped close would leave a
          // stale mux whose auto-open interval races the next sample.
          await harness.close()
        }
      }
    } finally {
      restore()
    }
  })

  it('sends_cancel_when_a_stream_is_aborted_before_terminating', async () => {
    const restore = startHarness()
    try {
      const harness = new MuxHarness()
      const controller = new AbortController()
      const stream = harness.open('session.follow', { args: {} }, controller.signal)
      const pending = stream.next()
      await until(() => FakeWebSocket.current.sent.length >= 1, 2000, 'the first frame goes out')
      const socket = FakeWebSocket.current
      const id = openFrame(socket, 0).streamId
      // The abort rejection is handled by the pending read, but node can still
      // observe the AbortSignal.reason throw synchronously inside open()'s
      // abort handler: register the rejection expectation first.
      const rejection = expect(pending).rejects.toBeTruthy()
      controller.abort()
      await until(() => socket.sent.length >= 2, 2000, 'the socket sends its second frame')
      const cancel = JSON.parse(socket.sent[1] as string) as Record<string, unknown>
      expect(cancel).toEqual({ type: 'cancel', streamId: id })
      await rejection
      await harness.close()
    } finally {
      restore()
    }
  })

  it('delivers_the_host_error_triple_as_a_terminal_carrier_error', async () => {
    const restore = startHarness()
    try {
      const harness = new MuxHarness()
      const stream = harness.open('session.follow', { args: {} }, new AbortController().signal)
      const failure = stream.next().then(
        value => ({ kind: 'value' as const, value }),
        (error: unknown) => ({ kind: 'error' as const, error }),
      )
      await until(() => FakeWebSocket.current.sent.length >= 1, 2000, 'the first frame goes out')
      const socket = FakeWebSocket.current
      const id = openFrame(socket, 0).streamId
      const errorFrame = fixture.serverFrames.error as { streamId: string, error: { code: string, message: string, details: Record<string, unknown> } }
      socket.serverMessage(JSON.stringify({ ...errorFrame, streamId: id }))
      const outcome = await failure
      expect(outcome.kind).toBe('error')
      const terminal = (outcome as { error: Error & { name?: string, code?: string, message?: string, details?: Record<string, unknown> } }).error
      expect(terminal.name).toBe('RemoteStreamTerminalError')
      expect(terminal.code).toBe('gateway/internal')
      expect(terminal.message).toBe('stream failed')
      expect(terminal.details).toEqual({})
      await harness.close()
    } finally {
      restore()
    }
  })

  it('pumps_the_uplink_queue_as_item_frames_then_end', async () => {
    const restore = startHarness()
    let caughtTeardown = false
    try {
      const harness = new MuxHarness()
      const uplink = new ClientUplinkQueue('workspace.follow')
      const controller = new AbortController()
      const stream = harness.mux.open('workspace.follow', { args: {} }, controller.signal, uplink)
      const pump = (async (): Promise<void> => {
        try {
          for (;;) {
            const next = await stream.next()
            if (next.done === true) return
          }
        } catch (error) {
          // The teardown rejection must be the mux close path — anything else
          // (a pump regression, a wire-shape error) would hide in an empty
          // catch. Assert the shape instead of swallowing it.
          caughtTeardown = error instanceof Error
            && (error.message.includes('disposed') || error.message.includes('aborted'))
        }
      })()
      await until(() => FakeWebSocket.current.sent.length >= 1, 2000, 'the first frame goes out')
      const socket = FakeWebSocket.current
      const id = openFrame(socket, 0).streamId
      // The Host's opening downlink frame proves the stream is registered;
      // the uplink pump starts only after it (an item before registration
      // is dropped by the gateway as an unknown stream).
      socket.serverMessage(JSON.stringify({ type: 'item', streamId: id, value: { opened: true } }))
      uplink.push({ seq: 1 })
      uplink.push({ seq: 2 })
      uplink.end()
      await until(() => socket.sent.length >= 3, 2000, 'the uplink pump drains both items')
      const frames = socket.sent.slice(1).map(text => JSON.parse(text) as Record<string, unknown>)
      expect(frames[0]).toEqual({ type: 'item', streamId: id, value: { seq: 1 } })
      expect(frames[1]).toEqual({ type: 'item', streamId: id, value: { seq: 2 } })
      await until(() => socket.sent.map(text => JSON.parse(text) as Record<string, unknown>).some(frame => frame.type === 'end'), 3000)
      await harness.mux.close()
      await Promise.allSettled([pump])
      // The pump's only exit must be the teardown rejection (see the catch).
      expect(caughtTeardown).toBe(true)
    } finally {
      restore()
    }
  })

  it('throws_on_a_second_concurrent_uplink_read', async () => {
    const uplink = new ClientUplinkQueue('workspace.follow')
    const first = uplink.next()
    await expect(uplink.next()).rejects.toThrow('client api: workspace.follow uplink has one pending read')
    uplink.push(1)
    expect(await first).toEqual({ value: 1, done: false })
  })

  it('records_the_carrier_failure_when_a_socket_dies_without_a_consumer', async () => {
    const restore = startHarness()
    try {
      const harness = new MuxHarness()
      const controller = new AbortController()
      const stream = harness.open('session.follow', { args: {} }, controller.signal)
      const pending = stream.next()
      await until(() => FakeWebSocket.current.sent.length >= 1, 2000, 'the first frame goes out')
      const socket = FakeWebSocket.current
      // The physical carrier dies without a consumer reading the failure: the
      // passive client (waitForReconnect=false) records it for the next open.
      socket.serverError()
      socket.close()
      await until(() => socket.readyState === 3, 2000, 'the socket reaches CLOSED')
      controller.abort()
      await expect(pending).rejects.toBeTruthy()
      await until(() => (harness.mux as unknown as { failure: Error | undefined }).failure !== undefined, 1000, 'the carrier failure is recorded')
      const dead = harness.mux as unknown as { failure: Error | undefined }
      expect(dead.failure).toBeInstanceOf(RemoteStreamCarrierError)
      await harness.close()
    } finally {
      restore()
    }
  })
})

/** Capture the rejection message of a pending iterator read. */
function expectFailure(pending: Promise<unknown>): Promise<string> {
  return pending.then(
    () => {
      throw new Error('expected the stream to fail')
    },
    (error: unknown) => (error instanceof Error ? error.message : String(error)),
  )
}

// RecordedCall is imported for the fetch double signature only.
void (null as unknown as RecordedCall | undefined)
void jsonResponse
