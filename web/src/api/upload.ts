/** The attachment upload carriers (W6-a; the dsh `client/file-upload` client
 * half transcribed to this project's single-client build).
 *
 * dsh splits by body kind, and this module keeps that split:
 *
 * 1. exact bytes (`Uint8Array`) ride the **unary** `fileUploads.upload`
 *    endpoint (canonical base64 in, the staged receipt out). It composes the
 *    same `/api` caller every other namespace uses, so a refusal arrives as
 *    the structured `{code, message, details}` triple.
 * 2. a browser `Blob`/`File` rides **`POST /api/session/uploadFileBinary`**
 *    as raw `application/octet-stream`. That route answers HTTP 200 for both
 *    arms (the dsh `handleFileUploadHttp` contract), so a failure is a
 *    `{ok:false,error}` envelope inside a successful response.
 *
 * Both carriers answer the same `{receiptId, file}` value. The receipt is
 * what a later `session.prompt` file part claims; the durable `file`
 * reference is what the claim resolves into.
 *
 * Transport is a seam (`FileUploadTransport`) so the node-only web gate can
 * drive the parse/pump logic with a fake. dsh selects between a Web Worker
 * (progress events off the main thread) and a custom same-context `fetch`;
 * this build has no Worker lane (the gate is node-only), so the default
 * transport is a plain same-context `fetch`. That difference is registered
 * in PRD 19.2 — the observable contract (one POST, one JSON envelope) is
 * unchanged, only the carrier's threading story differs.
 */

import { transportError } from './errors.ts'
import type { RpcCaller } from '../transport/index.ts'
import { ApiError, callApi } from './rpc.ts'

/** The authenticated raw-byte route (the dsh `FILE_UPLOAD_PATH`). */
export const FILE_UPLOAD_PATH = '/api/session/uploadFileBinary'

/** Browser-relative form of {@link FILE_UPLOAD_PATH} (no leading slash). */
export const FILE_UPLOAD_ROUTE = FILE_UPLOAD_PATH.slice(1)

/** One durable file reference (the dsh `FileAttachmentRef` wire shape). */
export interface FileAttachmentRef {
  readonly attachmentId: string
  readonly name: string
  readonly bytes: number
}

/** One staged upload: the claim authority plus the stored reference. */
export interface FileUploadValue {
  readonly receiptId: string
  readonly file: FileAttachmentRef
}

/** Monotone byte progress for a body the transport streams. */
export interface FileUploadProgress {
  readonly loaded: number
  readonly total?: number
}

/** One transport request: a document-relative route and its raw body. */
export interface FileUploadRequest {
  readonly path: string
  readonly body: Blob | ReadableStream<Uint8Array>
  readonly headers: Readonly<Record<string, string>>
  readonly signal?: AbortSignal
  readonly onProgress?: (progress: FileUploadProgress) => void
}

/** One transport answer: the HTTP status and its text body. */
export interface FileUploadResponse {
  readonly status: number
  readonly body: string
}

/** A carrier that posts one raw body (the dsh `FileUploadTransport`). */
export type FileUploadTransport = (request: FileUploadRequest) => Promise<FileUploadResponse>

/** The fetch-shaped seam a page may override (the dsh `ClientFileUploadHooks`). */
export type FileUploadFetch = (input: string | URL, init: RequestInit) => Promise<Response>

/** The global hook a page installs before the app boots (dsh
 * `__DSH_FILE_UPLOAD__`; the fr brand name). */
export interface ClientFileUploadHooks {
  readonly fetch: FileUploadFetch
}

/** Whether a value is a plain record. */
function isRecord(value: unknown): value is Record<PropertyKey, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

/**
 * Parse one raw-route answer body into the receipt value (the dsh
 * `parseFileUploadResult`).
 *
 * An HTTP-200 body answers one of two arms, and both are validated
 * field-by-field: a malformed envelope throws instead of handing the caller
 * an undefined field. A `{ok:false}` arm raises the business triple as
 * `ApiError`, which is the same class every other `/api` call raises.
 *
 * @param body - the response text.
 * @returns the staged receipt.
 * @throws {ApiError} when the body carries a business failure.
 * @throws {TypeError} when the body is not a well-formed envelope.
 */
export function parseFileUploadResult(body: string): FileUploadValue {
  const value: unknown = JSON.parse(body)
  if (!isRecord(value) || typeof value.ok !== 'boolean') {
    throw new TypeError('file upload transport returned an invalid result')
  }
  if (!value.ok) {
    const error = value.error
    if (
      !isRecord(error)
      || typeof error.code !== 'string'
      || typeof error.message !== 'string'
      || !isRecord(error.details)
    ) {
      throw new TypeError('file upload transport returned an invalid failure')
    }
    throw new ApiError(error.code, error.message, error.details)
  }
  const result = value.value
  const file = isRecord(result) ? result.file : undefined
  if (
    !isRecord(result)
    || typeof result.receiptId !== 'string'
    || !isRecord(file)
    || typeof file.attachmentId !== 'string'
    || typeof file.name !== 'string'
    || typeof file.bytes !== 'number'
    || !Number.isSafeInteger(file.bytes)
    || file.bytes < 0
  ) {
    throw new TypeError('file upload transport returned an invalid receipt')
  }
  return {
    receiptId: result.receiptId,
    file: {
      attachmentId: file.attachmentId,
      name: file.name,
      bytes: file.bytes,
    },
  }
}

/** The canonical-base64 bytes of one `Uint8Array` (no main-thread byte loop:
 * `btoa` over a Latin-1 view, chunked so a large buffer cannot overflow the
 * argument list). */
export function bytesToBase64(bytes: Uint8Array): string {
  const CHUNK = 0x8000
  let binary = ''
  for (let offset = 0; offset < bytes.length; offset += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + CHUNK))
  }
  return btoa(binary)
}

/** The default carrier: one same-context `fetch` POST with `credentials`
 * included (the auth cookie is same-origin). */
export function fetchTransport(doFetch: FileUploadFetch = (input, init) => fetch(input, init)): FileUploadTransport {
  return async (request) => {
    const init: RequestInit & { duplex?: 'half' } = {
      method: 'POST',
      headers: request.headers,
      body: request.body,
      credentials: 'include',
      ...(request.body instanceof ReadableStream ? { duplex: 'half' as const } : {}),
      ...(request.signal === undefined ? {} : { signal: request.signal }),
    }
    const response = await doFetch(request.path, init)
    // `fetch` reports no upload progress for a request body; a caller that
    // needs progress reports the bytes it has already staged itself.
    request.onProgress?.({ loaded: 0 })
    return { status: response.status, body: await response.text() }
  }
}

/** The global hook's fetch override, when a page installed one. */
function hookedFetch(): FileUploadFetch | undefined {
  const hook = (globalThis as { __FR_FILE_UPLOAD__?: ClientFileUploadHooks }).__FR_FILE_UPLOAD__
  return hook?.fetch
}

/** The upload face the draft registry composes. */
export interface FileUploadApi {
  /**
   * Store one file for a session.
   * @param sessionId - the session that owns the staged receipt.
   * @param data - browser Blob/File (raw route) or exact bytes (unary).
   * @param name - optional display name.
   * @param signal - optional cancellation.
   * @param onProgress - optional byte-progress observer.
   * @returns the staged receipt.
   */
  upload(
    sessionId: string,
    data: Blob | Uint8Array | ReadableStream<Uint8Array>,
    name?: string,
    signal?: AbortSignal,
    onProgress?: (progress: FileUploadProgress) => void,
  ): Promise<FileUploadValue>
}

/** Compose the upload face over one `/api` caller and one carrier. */
export function createFileUploadApi(rpc: RpcCaller, transport?: FileUploadTransport): FileUploadApi {
  const carrier = transport ?? fetchTransport(hookedFetch())
  return {
    async upload(sessionId, data, name, signal, onProgress) {
      if (data instanceof Uint8Array) {
        const request: Record<string, unknown> = { data: bytesToBase64(data) }
        if (name !== undefined) request.name = name
        return callApi<FileUploadValue>(
          rpc,
          'fileUploads/upload',
          { agentId: sessionId, request },
          signal,
        )
      }
      const query = new URLSearchParams({ sessionId })
      if (name !== undefined) query.set('name', name)
      const response = await carrier({
        path: `${FILE_UPLOAD_ROUTE}?${query.toString()}`,
        body: data,
        headers: { 'content-type': 'application/octet-stream' },
        ...(signal === undefined ? {} : { signal }),
        ...(onProgress === undefined ? {} : { onProgress }),
      })
      if (response.status !== 200) {
        throw transportError(`file upload transport failed with HTTP ${String(response.status)}`)
      }
      return parseFileUploadResult(response.body)
    },
  }
}
