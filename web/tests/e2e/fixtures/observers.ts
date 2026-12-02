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

/** Attaches the four observers; returns the live arrays. */
export function observeFailures(page: Page): Observers {
  const o: Observers = {
    consoleProblems: [],
    pageErrors: [],
    requestFailures: [],
    badApi: [],
  }
  page.on('console', (message) => {
    if (message.type() === 'error' || message.type() === 'warning') {
      o.consoleProblems.push(`[${message.type()}] ${message.text()}`)
    }
  })
  page.on('pageerror', (error) => {
    o.pageErrors.push(error.message)
  })
  page.on('requestfailed', (request) => {
    if (isNoise(request.url())) return
    o.requestFailures.push(`${request.method()} ${request.url()} -> ${request.failure()?.errorText ?? '?'}`)
  })
  page.on('response', (response) => {
    if (!response.url().includes('/api/')) return
    if (response.status() >= 500) {
      o.badApi.push(`${response.url()} -> http/${String(response.status())}`)
      return
    }
    // A 2xx envelope carrying the not-wired sentinel is the same breach: the
    // face answered OK-shaped but nothing is behind it (the W6-f gap class).
    void response.text().then((body) => {
      if (body.includes(SERVICE_GAP_TOKEN)) {
        o.badApi.push(`${response.url()} -> ${SERVICE_GAP_TOKEN}`)
      }
    }).catch(() => {})
  })
  return o
}

/** The floor assertion, also usable inline mid-case. */
export function expectNoFailures(o: Observers): void {
  expect(o.pageErrors, `uncaught page errors:\n${o.pageErrors.join('\n')}`).toEqual([])
  expect(o.consoleProblems, `console problems:\n${o.consoleProblems.join('\n')}`).toEqual([])
  expect(o.requestFailures, `failed requests:\n${o.requestFailures.join('\n')}`).toEqual([])
  expect(o.badApi, `bad /api answers:\n${o.badApi.join('\n')}`).toEqual([])
}
