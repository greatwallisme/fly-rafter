/** The shared older-history page walk (the WEB-04 loader body): one
 * `session/page` call carrying the dsh standing window (HISTORY_PAGE_OPTIONS)
 * against the timeline's current head, so `beforeSeq` always cuts on a
 * `turn/start` and the prepended page keeps every round's header context.
 * Both loaders (the selected view and the retained dock chat) walk through
 * here; the callers own the in-flight guard, the prepend, and the failure
 * surface — this module is only the wire call. */

import { createWebConnectionRpc } from './index.ts'
import { callApi, type SessionAddress } from './rpc.ts'
import { HISTORY_PAGE_OPTIONS, type SessionEventLike } from './stream.ts'

/** One older page: the events and whether history continues below them. */
export interface OlderPage {
  readonly events: readonly SessionEventLike[]
  readonly hasMore: boolean
}

/** Walk one older page back from the timeline head. Resolves `undefined`
 * when the page applies nothing (no more history); throws on transport
 * failure for the caller to surface. */
export async function walkOlderPage(args: {
  readonly address: SessionAddress
  /** The snapshot cursor the timeline currently holds (`throughSeq`). */
  readonly cursor: number
  /** The timeline's current first seq (`beforeSeq` — the walk base). */
  readonly firstSeq: number | undefined
}): Promise<OlderPage | undefined> {
  const page = await callApi<{ records: readonly { event: SessionEventLike }[]; hasMore: boolean }>(
    createWebConnectionRpc(),
    'session/events',
    {
      address: args.address,
      throughSeq: args.cursor,
      ...(args.firstSeq === undefined ? {} : { beforeSeq: args.firstSeq }),
      // dsh's standing page options (the Session.loadOlder face): the window
      // cuts at a `turn/start` once 50 messages and two turns are covered
      // (500 cap), so `beforeSeq` never lands mid-turn.
      maxMessages: HISTORY_PAGE_OPTIONS.maxMessages,
      turnWindow: HISTORY_PAGE_OPTIONS.turnWindow,
    },
  )
  const events = page.records.map((record) => record.event)
  if (events.length === 0) return undefined
  return { events, hasMore: page.hasMore }
}
