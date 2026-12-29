/** The session row actions' call face and title arithmetic (W6-c; the dsh
 * `ui-workspace/src/client/session-actions/` + `client/sessions/service.ts`
 * counterparts).
 *
 * Every helper composes `callApi` (the `/api` envelope) and raises `ApiError`
 * with the backend's structured triple. `increasedForkTitle` is a pure
 * function so the arithmetic is testable without a transport; the fork's
 * "create then rename" sequencing lives in `forkSession`.
 */

import { callApi, ApiError } from './rpc.ts'
import type { RpcCaller } from '../transport/index.ts'
import {
  workspaceArchiveSession,
  workspacePinSession,
  workspaceUnarchiveSession,
  workspaceUnpinSession,
} from './workspace.ts'

/**
 * Increment a trailing fork number while preserving its half-width or
 * full-width parentheses; an unnumbered title starts with ` (1)`.
 * @param title - source session's durable title.
 * @returns the title assigned to the fork child.
 */
export function increasedForkTitle(title: string): string {
  const ascii = /^(.*?)\((\d+)\)$/u.exec(title)
  if (ascii?.[1] !== undefined && ascii[2] !== undefined) {
    return `${ascii[1]}(${BigInt(ascii[2]) + 1n})`
  }
  const fullWidth = /^(.*?)（(\d+)）$/u.exec(title)
  if (fullWidth?.[1] !== undefined && fullWidth[2] !== undefined) {
    return `${fullWidth[1]}（${BigInt(fullWidth[2]) + 1n}）`
  }
  return `${title} (1)`
}

/** The `session.fork` failure (the dsh `SessionForkError`: carries the source id). */
export class SessionForkError extends Error {
  constructor(readonly rpcError: ApiError) {
    super(rpcError.message)
    this.name = 'SessionForkError'
  }
}

/** The post-creation child-title rename rejected while the fork itself
 * succeeded: the branch exists on the host, so callers must still refresh
 * the list and must not report the fork as failed. */
export class ForkChildRenameError extends Error {
  constructor(readonly rpcError: ApiError) {
    super(rpcError.message)
    this.name = 'ForkChildRenameError'
  }
}

/** Fork one side conversation (the dsh `sidechat.fork` host call): the child
 * branches at the source's latest stored event and is listed under its
 * source once used. */
export async function sidechatFork(
  rpc: RpcCaller,
  sessionId: string,
  titlePrefix?: string,
): Promise<string> {
  const value = await callApi<{ sessionId: string }>(rpc, 'sidechat/fork', {
    sessionId,
    ...(titlePrefix === undefined ? {} : { titlePrefix }),
  })
  return value.sessionId
}

/** One fork request (the dsh `ISessions['fork']` options, reduced to what the
 * row menu and the branch button send). */
export interface ForkOptions {
  readonly sessionId: string
  readonly atSeq?: number
  readonly allowMigration?: boolean
  /** Observer before the optional child-title update. */
  readonly onCreated?: (childId: string) => void
}

/**
 * Fork one session (the dsh `manager.fork`): the host call, then the optional
 * inherited-title increment. A rename failure after creation throws but does
 * NOT roll the child back (dsh `service.ts:459-483`).
 * @param rpc - the connection caller.
 * @param opts - source, boundary, and the creation observer.
 * @param sourceTitle - the source's current title; when present the child is
 * renamed to `increasedForkTitle(sourceTitle)` after creation.
 * @returns the child session id.
 * @throws {SessionForkError} when the host refuses the fork.
 */
export async function forkSession(
  rpc: RpcCaller,
  opts: ForkOptions,
  sourceTitle: string | undefined,
): Promise<string> {
  let childId: string
  try {
    const value = await callApi<{ sessionId: string }>(rpc, 'session/fork', {
      sessionId: opts.sessionId,
      ...(opts.atSeq === undefined ? {} : { atSeq: opts.atSeq }),
      ...(opts.allowMigration === undefined ? {} : { allowMigration: opts.allowMigration }),
    })
    childId = value.sessionId
  } catch (error) {
    if (error instanceof ApiError) throw new SessionForkError(error)
    throw error
  }
  opts.onCreated?.(childId)
  if (sourceTitle !== undefined) {
    try {
      const renamed = await callApi<unknown>(rpc, 'session/rename', {
        sessionId: childId,
        title: increasedForkTitle(sourceTitle),
      })
      void renamed
    } catch (error) {
      // A rename refusal is not a fork refusal: the branch exists, so the
      // caller refreshes and reports the title inheritance failure alone.
      if (error instanceof ApiError) throw new ForkChildRenameError(error)
      throw error
    }
  }
  return childId
}

/** Rename one session (the dsh `SessionRenameDialogInjected.renameSession`). */
export async function renameSession(
  rpc: RpcCaller,
  sessionId: string,
  title: string,
): Promise<{ title: string, seq: number }> {
  return await callApi(rpc, 'session/rename', { sessionId, title })
}

/** Pin / unpin / archive / unarchive one session (the workspace Remote faces). */
export const sessionPin = workspacePinSession
export const sessionUnpin = workspaceUnpinSession
export const sessionArchive = workspaceArchiveSession
export const sessionUnarchive = workspaceUnarchiveSession

/** Why one archive request was refused for running work (the dsh
 * `workspace/session-active` activity list). fr never returns this code — the
 * function exists so the caller's arm is explicit rather than absent. */
export interface SessionActivity {
  readonly kind: string
  readonly items?: readonly { readonly id: string, readonly label?: string }[]
}

/**
 * Write arbitrary plain text to the clipboard (the dsh `writeClipboard`, the
 * shared body behind the session-id and message copy actions).
 * @param text - the text to copy.
 * @returns whether the write succeeded.
 */
export async function writeClipboardText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard === undefined) return false
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    return false
  }
}

/**
 * Copy one Session id to the clipboard (the dsh `writeClipboard`).
 * @param sessionId - the id to copy.
 * @returns whether the write succeeded.
 */
export async function copySessionId(sessionId: string): Promise<boolean> {
  return writeClipboardText(sessionId)
}
