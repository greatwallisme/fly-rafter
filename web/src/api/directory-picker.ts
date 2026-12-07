/** The directory-picker api surface (appendix v3 §11.4 `directoryPicker`
 * rows; fr-web-api `native` roster). The browser backend serves `list` /
 * `createDirectory`; `pick` (the native chooser) is honestly unavailable on
 * the web host, so it is not exposed here. Errors raise verbatim — a failed
 * call never fabricates a directory row. */

import type { RpcCaller } from '../transport/rpc.ts'

/** One enterable directory child in a listing level. */
export interface DirectoryPickerEntry {
  readonly name: string
  readonly path: string
  readonly hidden: boolean
}

/** One directory listing level (the dsh `directory-picker-browse` face). */
export interface DirectoryPickerListing {
  readonly path: string
  readonly home: string
  readonly crumbs: readonly { readonly name: string; readonly path: string }[]
  readonly entries: readonly DirectoryPickerEntry[]
  readonly truncated: boolean
}

/** The unary call helper (the `{args}` wire wrapper; failures raise). */
async function call(rpc: RpcCaller, method: string, args: Record<string, unknown>, _signal?: AbortSignal): Promise<unknown> {
  const raw: unknown = await rpc.call('/api', method, { args })
  const shape = raw as {
    ok?: boolean
    value?: unknown
    error?: { code?: string, message?: string }
  }
  if (shape.ok !== true) {
    const code = typeof shape.error?.code === 'string' ? shape.error.code : 'gateway/internal'
    const message = typeof shape.error?.message === 'string' ? shape.error.message : 'the directory call failed'
    throw Object.assign(new Error(message), { code, name: 'ApiError' })
  }
  return shape.value
}

/** Lists one directory level (defaults to the home directory). */
export async function directoryPickerList(rpc: RpcCaller, path?: string, signal?: AbortSignal): Promise<DirectoryPickerListing> {
  return await call(rpc, 'directoryPicker/list', path === undefined ? {} : { path }, signal) as DirectoryPickerListing
}

/** Creates one single-segment child directory, answering the created path (the
 * dsh `createDirectory` twin). */
export async function directoryPickerCreateDirectory(rpc: RpcCaller, path: string, name: string): Promise<string> {
  return await call(rpc, 'directoryPicker/createDirectory', { path, name }) as string
}
