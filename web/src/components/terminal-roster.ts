/** The sidebar terminal roster decisions (the dsh `ui-sidebar-terminal`
 * `openAgentTerminals`/`closeEndedAgentTerminals` rules and the
 * `AgentTerminalOpener` watch), kept pure so the tests exercise the
 * exact transitions without a DOM. */

import type { WebTerminalInfo } from '../api/terminal.ts'

/** One open page tab (the identity plus its recovered info). */
export interface TerminalTab {
  readonly id: string
  readonly info: WebTerminalInfo | undefined
}

/** Whether one terminal is an Agent terminal still running (the dsh
 * `info.origin === 'agent' && info.state === 'running'` gate). */
export function isAgentRunning(info: WebTerminalInfo): boolean {
  return info.origin === 'agent' && info.state === 'running'
}

/** The ids the roster lists under Agent control (`origin=agent`,
 * `control=agent`): one that leaves this set while the Agent controls
 * it was ended by the Agent or its Session. */
export function agentControlledIds(roster: readonly WebTerminalInfo[]): ReadonlySet<string> {
  return new Set(
    roster
      .filter((info) => info.origin === 'agent' && info.control === 'agent')
      .map((info) => info.id),
  )
}

/** The Agent terminals a watch roster newly surfaces for the opener
 * (running Agent terminals not yet seen for this Session). */
export function newAgentTerminals(
  roster: readonly WebTerminalInfo[],
  seen: ReadonlySet<string>,
): readonly WebTerminalInfo[] {
  return roster.filter((info) => isAgentRunning(info) && !seen.has(info.id))
}

/** Applies one whole-roster frame to the page's open tabs: existing
 * tabs adopt the fresh info, newly listed running Agent terminals open
 * tabs, and tabs of Agent terminals that left the roster while under
 * Agent control close. Lists the opened and closed identities. */
export function applyTerminalRoster(
  tabs: readonly TerminalTab[],
  roster: readonly WebTerminalInfo[],
  previousAgentControlled: ReadonlySet<string>,
): {
  readonly tabs: readonly TerminalTab[]
  readonly agentControlled: ReadonlySet<string>
  readonly added: readonly string[]
  readonly ended: readonly string[]
} {
  const byId = new Map(roster.map((info) => [info.id, info]))
  const listed = new Set(byId.keys())
  const ended = [...previousAgentControlled].filter((id) => !listed.has(id))
  const endedSet = new Set(ended)
  const kept = tabs
    .filter((tab) => !endedSet.has(tab.id))
    .map((tab) => {
      const info = byId.get(tab.id)
      return info === undefined || info === tab.info ? tab : { ...tab, info }
    })
  const known = new Set(kept.map((tab) => tab.id))
  const added: TerminalTab[] = []
  for (const info of roster) {
    if (!isAgentRunning(info) || known.has(info.id)) continue
    known.add(info.id)
    added.push({ id: info.id, info })
  }
  return {
    tabs: [...kept, ...added],
    agentControlled: agentControlledIds(roster),
    added: added.map((tab) => tab.id),
    ended,
  }
}

/** Pending focus requests from the opener: the next TerminalPage render
 * or watch frame selects the identity, and the request is consumed once. */
const focusRequests = new Map<string, string[]>()

/** Asks the Session's terminal page to select one identity. */
export function requestTerminalFocus(sessionId: string, terminalId: string): void {
  const pending = focusRequests.get(sessionId)
  if (pending === undefined) focusRequests.set(sessionId, [terminalId])
  else if (!pending.includes(terminalId)) pending.push(terminalId)
}

/** Drains the Session's pending focus requests (oldest first). */
export function drainTerminalFocus(sessionId: string): readonly string[] {
  const pending = focusRequests.get(sessionId)
  if (pending === undefined) return []
  focusRequests.delete(sessionId)
  return pending
}
