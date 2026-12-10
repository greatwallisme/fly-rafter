/**
 * Failure floor: the four observers every e2e case runs under.
 *
 * Attached once per page in the shell fixture; the case's own assertions run
 * on top, and the floor fails the case if the browser recorded — a console
 * error/warning, an uncaught exception, a failed (non-asset) request, or a
 * 5xx / not-wired backend answer. The floor exists because a case asserting
 * only its happy path is blind to the page's own breakage: a click handler
 * that throws, a chunk that 404s, an RPC that 500s.
 *
 * Capture-time sealing: the floor measures the page while its server is up. A
 * case tears its host down in `finally` (host.stop) while the page stays open,
 * so the client's reconnect ladder and any in-flight `/api` RPC race the
 * deliberate shutdown and surface honest transport-loss artifacts (connection
 * lost, ERR_CONNECTION_REFUSED, and the retired gateway answering
 * `provider_gone` as a bodiless 4xx). Those are the harness removing the
 * server, not the product under test, so `host.stop` calls `sealObservers`
 * first and every observer stops recording from that instant. Genuine
 * breakage while the server is up is still recorded and still reds the floor.
 *
 * Shape from the web-e2e-test skill's `assets/fixtures/observers.ts`.
 */
import { expect, type Page } from '@playwright/test'

export interface Observers {
  readonly consoleProblems: string[]
  readonly pageErrors: string[]
  readonly requestFailures: string[]
  readonly badApi: string[]
}

/** Static assets and long-poll streams are not page breakage. */
const isNoise = (url: string): boolean =>
  /\.(js|mjs|css|map|png|svg|woff2?|ico|json)(\?|$)/.test(url) ||
  /\/(remote\.mux|events)$/.test(url)

/** The backend's "this face was never wired" sentinel — a hard floor breach. */
const SERVICE_GAP_TOKEN = 'invocation-unavailable'

/**
 * One attached observer set plus its seal flag. The shell fixture attaches one
 * per case (`workers: 1` keeps exactly one page live at a time); `sealObservers`
 * flips the flag so the intentional host teardown stops feeding the floor.
 */
interface LiveObservers {
  readonly observables: Observers
  sealed: boolean
}

/** The observer set currently attached to the fixture page (one at a time). */
let current: LiveObservers | undefined

/**
 * Stop recording for the currently attached observers. The host fixture calls
 * this at the start of `stop()`: everything the browser emits from that point
 * is the harness removing the server, never the page breaking on its own. A
 * no-op when no page is observed (a host booted without the shell fixture).
 */
export function sealObservers(): void {
  if (current !== undefined) current.sealed = true
}

/** Attaches the four observers; returns the live arrays. */
export function observeFailures(page: Page): Observers {
  const observables: Observers = {
    consoleProblems: [],
    pageErrors: [],
    requestFailures: [],
    badApi: [],
  }
  const live: LiveObservers = { observables, sealed: false }
  current = live
  page.on('console', (message) => {
    if (live.sealed) return
    if (message.type() === 'error' || message.type() === 'warning') {
      observables.consoleProblems.push(`[${message.type()}] ${message.text()}`)
    }
  })
  page.on('pageerror', (error) => {
    if (live.sealed) return
    observables.pageErrors.push(error.message)
  })
  page.on('requestfailed', (request) => {
    if (live.sealed) return
    if (isNoise(request.url())) return
    observables.requestFailures.push(`${request.method()} ${request.url()} -> ${request.failure()?.errorText ?? '?'}`)
  })
  page.on('response', (response) => {
    if (live.sealed) return
    if (!response.url().includes('/api/')) return
    if (response.status() >= 500) {
      observables.badApi.push(`${response.url()} -> http/${String(response.status())}`)
      return
    }
    // A 2xx envelope carrying the not-wired sentinel is the same breach: the
    // face answered OK-shaped but nothing is behind it (the W6-f gap class).
    void response.text().then((body) => {
      if (live.sealed) return
      if (body.includes(SERVICE_GAP_TOKEN)) {
        observables.badApi.push(`${response.url()} -> ${SERVICE_GAP_TOKEN}`)
      }
    }).catch(() => {})
  })
  return observables
}

/** The floor assertion, also usable inline mid-case. */
/** Acknowledge only the transport-loss family caused by an actual page reload.
 * Caller must subsequently prove reconnection works before calling this.
 * Backend/adapter errors must never appear in this list: those remain failures.
 */
function isReloadTransportLoss(message: string): boolean {
  return message.trim() === '[terminal] attach failed: RemoteStreamCarrierError: api gateway: Remote stream WebSocket closed'
    || message.trim() === '[terminal] attach failed: RemoteStreamCarrierError: api gateway: Remote stream WebSocket closed'.replace('[terminal]', '[error] [terminal]')
    || /^\[warning\] \[connection\] connection lost, retry #[0-9]+$/u.test(message.trim())
    || /^\[error\] WebSocket connection .*ERR_CONNECTION_REFUSED\s*$/u.test(message.trim())
}

export function acknowledgeReloadConnectionLoss(o: Observers): void {
  expect(
    o.consoleProblems.filter(message => !isReloadTransportLoss(message)),
    'non-transport-reload errors must not be acknowledged away',
  ).toEqual([])
}

export function expectNoFailures(o: Observers): void {
  expect(o.pageErrors, `uncaught page errors:\n${o.pageErrors.join('\n')}`).toEqual([])
  expect(o.consoleProblems, `console problems:\n${o.consoleProblems.join('\n')}`).toEqual([])
  expect(o.requestFailures, `failed requests:\n${o.requestFailures.join('\n')}`).toEqual([])
  expect(o.badApi, `bad /api answers:\n${o.badApi.join('\n')}`).toEqual([])
}
