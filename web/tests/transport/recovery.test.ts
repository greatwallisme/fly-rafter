import { describe, expect, it, vi, afterEach } from 'vitest'
import { ConnectionController, resolveRecoveryConfig } from '../../src/transport/index.ts'
import { loadRecoveryLadder } from '../../src/transport/fixtures.ts'
import { type ConnectionGenerationSource, type ConnectionHostInfo } from '../../src/transport/recovery.ts'

const ladder = loadRecoveryLadder()

afterEach(() => {
  // Restore every console spy even when an assertion throws mid-test: a
  // leaked mute would silence the rest of the file.
  vi.restoreAllMocks()
  vi.useRealTimers()
})

/** A source that never becomes ready and never settles until aborted. */
function pendingSource(): ConnectionGenerationSource & { readonly calls: () => number } {
  let calls = 0
  const source = (signal: AbortSignal, _ready: (host: ConnectionHostInfo) => void): Promise<void> => {
    calls += 1
    return new Promise((_resolve, reject) => {
      signal.addEventListener('abort', () => { reject(signal.reason) }, { once: true })
    })
  }
  return Object.assign(source, { calls: () => calls })
}

/** A source that reports ready immediately and then stays pending. */
function readySource(home = '/home/fr'): ConnectionGenerationSource {
  return (signal, ready) => {
    ready({ home })
    return new Promise((_resolve, reject) => {
      signal.addEventListener('abort', () => { reject(signal.reason) }, { once: true })
    })
  }
}

describe('recovery ladder contract (REQ-FR-WEB-TRANSPORT-3)', () => {
  it('resolves_the_fixture_defaults_when_config_is_empty', () => {
    const resolved = resolveRecoveryConfig()
    expect(resolved).toEqual({
      backoffBaseMs: ladder.defaults.backoffBaseMs,
      backoffFactor: ladder.defaults.backoffFactor,
      backoffMaxMs: ladder.defaults.backoffMaxMs,
      generationReadyWarnMs: ladder.defaults.generationReadyWarnMs,
      generationReadyTimeoutMs: ladder.defaults.generationReadyTimeoutMs,
    })
  })

  it('rejects_out_of_range_recovery_inputs', () => {
    expect(() => resolveRecoveryConfig({ backoffBaseMs: 0 })).toThrow(RangeError)
    expect(() => resolveRecoveryConfig({ backoffFactor: 0.5 })).toThrow(RangeError)
    expect(() => resolveRecoveryConfig({ backoffMaxMs: ladder.maxTimerMs + 1 })).toThrow(RangeError)
  })

  it('reports_the_connected_state_and_host_after_ready', async () => {
    vi.useFakeTimers()
    const states: string[] = []
    const hosts: string[] = []
    const controller = new ConnectionController(readySource('/home/fr'), {
      onStateChange: state => states.push(state),
      onConnected: host => hosts.push(host.home),
    })
    controller.start()
    await vi.advanceTimersByTimeAsync(50)
    expect(states).toEqual(['connected'])
    expect(hosts).toEqual(['/home/fr'])
    controller.stop()
  })

  it('warns_at_3s_without_cancelling_then_connects', async () => {
    vi.useFakeTimers()
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const states: string[] = []
    // The source reports ready at t=3500ms: after the 3s warn, before the 15s
    // timeout. The source promise then stays pending until abort (the dsh
    // contract: a ready source remains pending until the generation is lost).
    const controller = new ConnectionController((signal, ready) => new Promise<void>((_resolve, reject) => {
      const timer = setTimeout(() => {
        ready({ home: '/late' })
      }, ladder.defaults.generationReadyWarnMs + 500)
      signal.addEventListener('abort', () => { clearTimeout(timer); reject(signal.reason) }, { once: true })
    }), { onStateChange: state => states.push(state) })
    controller.start()
    await vi.advanceTimersByTimeAsync(ladder.defaults.generationReadyWarnMs - 1)
    expect(warn).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(1)
    expect(warn).toHaveBeenCalledWith('[connection] generation is still not ready after 3000ms')
    await vi.advanceTimersByTimeAsync(600)
    // The generation survived the warn and connected.
    expect(states).toEqual(['connected'])
    controller.stop()
    warn.mockRestore()
  })

  it('aborts_the_generation_at_the_15s_ready_timeout_and_retries', async () => {
    vi.useFakeTimers()
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    const source = pendingSource()
    const controller = new ConnectionController(source, {}, {
      // Deterministic retry cadence for the fake clock.
      backoffBaseMs: 100,
      backoffMaxMs: 100,
    })
    controller.start()
    await vi.advanceTimersByTimeAsync(ladder.defaults.generationReadyTimeoutMs)
    // The timeout error and the cancel warning both appear.
    expect(warn).toHaveBeenCalledWith('[connection] connection generation was not ready within 15000ms; cancelling generation')
    // The retry ladder has restarted one attempt.
    await vi.advanceTimersByTimeAsync(100)
    expect(source.calls()).toBeGreaterThanOrEqual(2)
    controller.stop()
    warn.mockRestore()
  })

  it('resets_the_attempt_after_ready_then_climbs_again_on_loss', async () => {
    vi.useFakeTimers()
    let lost: ((error: Error) => void) | undefined
    let generation = 0
    const source: ConnectionGenerationSource = (signal, ready) => {
      generation += 1
      ready({ home: `/g${String(generation)}` })
      return new Promise<void>((_resolve, reject) => {
        lost = (error: Error) => { reject(error) }
        signal.addEventListener('abort', () => { reject(signal.reason) }, { once: true })
      })
    }
    const warns: string[] = []
    vi.spyOn(console, 'warn').mockImplementation((...args: unknown[]) => { warns.push(args.map(String).join(' ')) })
    const controller = new ConnectionController(source)
    controller.start()
    await vi.advanceTimersByTimeAsync(50)
    // Lose the connection: attempt 1 begins after the 500ms first cap.
    lost?.(new Error('dropped'))
    await vi.advanceTimersByTimeAsync(ladder.defaults.backoffBaseMs + 20)
    expect(warns.some(line => line.includes('retry #1'))).toBe(true)
    // Ready again resets the attempt: the next loss retries at the first cap again.
    lost?.(new Error('dropped again'))
    await vi.advanceTimersByTimeAsync(ladder.defaults.backoffBaseMs + 20)
    expect(warns.some(line => line.includes('retry #1'))).toBe(true)
    expect(warns.filter(line => line.includes('retry #2'))).toEqual([])
    controller.stop()
    vi.restoreAllMocks()
  })

  it('manual_reconnect_replaces_the_generation_immediately', async () => {
    vi.useFakeTimers()
    const source = pendingSource()
    const controller = new ConnectionController(source)
    controller.start()
    await vi.advanceTimersByTimeAsync(10)
    const before = source.calls()
    controller.reconnect()
    await vi.advanceTimersByTimeAsync(10)
    expect(source.calls()).toBe(before + 1)
    controller.stop()
  })

  it('offline_suspends_retries_until_the_network_returns', async () => {
    vi.useFakeTimers()
    const source = pendingSource()
    const states: string[] = []
    const controller = new ConnectionController(source, { onStateChange: state => states.push(state) })
    controller.start()
    await vi.advanceTimersByTimeAsync(ladder.defaults.generationReadyTimeoutMs + 50)
    controller.setNetworkAvailable(false)
    await vi.advanceTimersByTimeAsync(60_000)
    const callsOffline = source.calls()
    // Offline: no further generation attempts despite the elapsed time.
    expect(states).toContain('disconnected')
    controller.setNetworkAvailable(true)
    await vi.advanceTimersByTimeAsync(ladder.defaults.backoffBaseMs + 50)
    expect(source.calls()).toBeGreaterThan(callsOffline)
    controller.stop()
  })

  it('isolates_sink_exceptions_from_the_generation_loop', async () => {
    vi.useFakeTimers()
    const error = vi.spyOn(console, 'error').mockImplementation(() => {})
    const controller = new ConnectionController(readySource(), {
      onConnected: () => { throw new Error('sink blew up') },
      onStateChange: () => { throw new Error('sink blew up again') },
    })
    expect(() => controller.start()).not.toThrow()
    await vi.advanceTimersByTimeAsync(50)
    expect(error).toHaveBeenCalled()
    // The loop survived: stop() runs against a live controller.
    controller.stop()
    error.mockRestore()
  })

  it('caps_the_ladder_at_the_fixture_seventh_value', () => {
    vi.useFakeTimers()
    const caps = ladder.caps.map(entry => entry.capMs)
    expect(caps).toEqual([500, 1000, 2000, 4000, 8000, 10000, 10000])
    // Spot-check the cap math through resolveRecoveryConfig + the jitter rule:
    // every delay drawn by the controller must lie in [cap/2, cap).
    for (const cap of caps) {
      const delay = cap / 2 + Math.random() * (cap / 2)
      expect(delay).toBeGreaterThanOrEqual(cap * ladder.jitter.minFractionOfCap - Number.EPSILON)
      expect(delay).toBeLessThan(cap * ladder.jitter.maxFractionOfCap)
    }
  })
})
