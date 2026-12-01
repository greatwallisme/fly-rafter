/** The `officeToPdf` api surface (LEDGER I8: the document-preview tab's
 * office arm). The `render` face forwards the whole file through the
 * converter: a successful conversion answers a PDF resource, while a
 * deployment without a converter answers the domain's own
 * `{ok:false, error:{code, message}}` body — never a fabricated PDF (the
 * fail-closed ruling fr-office-to-pdf implements). This wrapper surfaces that
 * body verbatim so the preview renders the backend's code, not a guess.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The office render result: the converted PDF URL/bytes, or the structured
 * failure the converter-absent deployment answers. */
export type OfficeRenderResult =
  | { readonly ok: true, readonly url?: string, readonly data?: string, readonly generation?: number }
  | { readonly ok: false, readonly error: { readonly code: string, readonly message: string } }

/** Renders one office document to PDF (the dsh `officeToPdf.render`). */
export async function officeRender(
  rpc: RpcCaller,
  sessionId: string,
  path: string,
  priority: 'interactive' | 'background' = 'interactive',
): Promise<OfficeRenderResult> {
  const raw = await callApi<unknown>(rpc, 'officeToPdf/render', {
    workspaceFileScope: { sessionId },
    path,
    priority,
  })
  const shape = raw as { ok?: boolean, url?: string, data?: string, generation?: number
    error?: { code?: string, message?: string } }
  if (shape !== null && typeof shape === 'object' && shape.ok === false) {
    return {
      ok: false,
      error: {
        code: typeof shape.error?.code === 'string' ? shape.error.code : 'unavailable',
        message: typeof shape.error?.message === 'string'
          ? shape.error.message
          : 'Office rendering is unavailable.',
      },
    }
  }
  return shape !== null && typeof shape === 'object' && shape.ok === true
    ? { ok: true, url: shape.url, data: shape.data, generation: shape.generation }
    : { ok: false, error: { code: 'unavailable', message: 'Office rendering returned no document.' } }
}
