/** The `@` reference source adapter (W6-b, REQ-FR-WEB-W6B-6/7): turns the
 * reference API's two arms plus the current session list into the menu
 * source the {@link MenuSession} drives.
 *
 * Both arms are fetched in parallel and each degrades to an empty array on
 * failure, so one arm's outage never blanks the other (dsh
 * `ui-reference/src/client/index.ts`'s `Promise.all` over per-arm
 * `result.ok ? result.value : []`).
 */

import type { InputTriggerCandidate } from '../slash/menu.ts'
import type { CandidateSource } from '../slash/session.ts'
import type { TriggerHit } from '../slash/detect.ts'
import {
  composeReferenceRows,
  crumbsFor,
  type FileReferenceCandidate,
  type SessionReferenceCandidate,
} from './at-token.ts'
import type { ReferenceApi } from '../../api/references.ts'

/** One session-list row fact the reference rows read (the age column). */
export interface SessionRowFact {
  readonly sessionId: string
  readonly updatedAt: number
  readonly origin?: 'subagent'
  readonly parentSessionId?: string
}

/** The reference source's inputs. */
export interface ReferenceSourceOptions {
  readonly api: ReferenceApi
  /** The session the composer belongs to (the `lookup:agent` parameter and
   * the child-of filter). */
  readonly sessionId: () => string | undefined
  /** The current session-list rows (the age source, shared with the list). */
  readonly rows: () => readonly SessionRowFact[]
  readonly now: () => number
  /** The host's home directory, for the `~` abbreviation. */
  readonly home: () => string | undefined
  /** The workspace cwd of the addressing session (a candidate in the same
   * workspace omits its location). */
  readonly cwd: () => string | undefined
}

/**
 * Build the `@` source.
 * @returns the menu source over the reference API.
 */
export function createReferenceSource(options: ReferenceSourceOptions): CandidateSource {
  return {
    name: 'reference',
    trigger: '@',
    showGroupTitle: false,
    async candidates(hit: TriggerHit, drilled: boolean, signal: AbortSignal): Promise<readonly InputTriggerCandidate[]> {
      const sessionId = options.sessionId()
      if (sessionId === undefined) return []
      const [files, sessions] = await Promise.all([
        options.api.listFiles(sessionId, hit.query, signal),
        hit.quoted ? Promise.resolve([] as readonly SessionReferenceCandidate[])
        : options.api.listSessions(sessionId, hit.query, signal),
      ])
      if (signal.aborted) return []
      const rows = options.rows()
      const cwd = options.cwd()
      const childFiltered = sessions.map((candidate) => {
        const row = rows.find(entry => entry.sessionId === candidate.sessionId)
        return {
          ...candidate,
          child: row?.origin === 'subagent' && row.parentSessionId === sessionId,
          sameWorkspace: candidate.cwd !== undefined && cwd !== undefined && candidate.cwd === cwd,
        }
      })
      // The header already names the directory being listed; rows repeat it
      // only when there is no header to carry it.
      const header = crumbsFor(hit.query, hit.quoted, drilled)
      return composeReferenceRows(files as readonly FileReferenceCandidate[], childFiltered, {
        quoted: hit.quoted,
        withHeader: header !== undefined,
        now: options.now(),
        home: options.home(),
        updatedAtOf: (id) => rows.find(entry => entry.sessionId === id)?.updatedAt ?? 0,
      })
    },
    header(hit: TriggerHit, drilled: boolean) {
      // Only a drill produces a trail (the pipeline-owned fact, threaded from
      // the menu session rather than inferred from the query text).
      return crumbsFor(hit.query, hit.quoted, drilled)
    },
  }
}
