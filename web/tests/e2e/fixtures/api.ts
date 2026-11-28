/**
 * The in-page `/api` RPC helper for the browser e2e lane.
 *
 * The browser cookie (v1) is admitted on `/api` as the browser Peer, so a call
 * issued from the page's own `fetch` rides the exact transport a real client
 * uses: same origin, same cookie jar, same envelope. This lets a case exercise a
 * roster namespace end to end (descriptor registered → adapter answers) without
 * a bespoke UI seat for the namespace — the seat/pure-RPC split is the web
 * profile's own shape, not a test shortcut.
 */

import type { Page } from '@playwright/test'

/** One `/api` RPC outcome: the business value, or the structured failure. */
export type ApiOutcome =
  | { readonly ok: true, readonly value: unknown }
  | { readonly ok: false, readonly code: string, readonly message: string }

/**
 * Calls one `/api/<endpoint>` unary method from inside the page and returns the
 * unwrapped envelope. `payload` is the `{args}` wrapper the adapter validates.
 *
 * @param page - the authenticated page (the cookie is already set).
 * @param endpoint - the `namespace/method` endpoint, e.g. `pluginInventory/list`.
 * @param args - the named arguments document (defaults to `{}`).
 * @returns the `{ok,value}` or `{ok:false,code,message}` outcome.
 */
export async function callApi(
  page: Page,
  endpoint: string,
  args: Record<string, unknown> = {},
): Promise<ApiOutcome> {
  return page.evaluate(
    async ([route, payload]) => {
      const response = await fetch(route as string, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          type: 'client-request',
          rpcId: crypto.randomUUID(),
          method: (route as string).slice('/api/'.length),
          payload: { args: payload },
        }),
      })
      if (!response.ok) {
        return { ok: false, code: `http/${String(response.status)}`, message: 'transport failure' }
      }
      const envelope = (await response.json()) as {
        result?: {
          ok?: boolean
          value?: unknown
          error?: { code?: string, message?: string }
        }
      }
      const result = envelope.result
      if (result?.ok === true) return { ok: true, value: result.value }
      return {
        ok: false,
        code: result?.error?.code ?? 'gateway/unknown',
        message: result?.error?.message ?? 'no error document',
      }
    },
    [`/api/${endpoint}`, args] as const,
  )
}
