/** Watches the selected Session's terminal roster while its header is
 * displayed and opens a dock terminal tab when the Agent starts one (the
 * dsh `AgentTerminalOpener` + `ui-sidebar-terminal` opener wiring). */

import { useEffect, useRef } from 'react'
import type { TerminalStreams } from '../api/terminal.ts'
import { newAgentTerminals } from '../components/terminal-roster.ts'

/** The per-Session identities the opener already surfaced. */
export type TerminalSeenMap = Map<string, Set<string>>

/**
 * Watches the Session's roster and calls `onOpen` once per new running
 * Agent terminal identity (the first roster may carry terminals that
 * existed before the page opened, as the dsh header opener does).
 * @param terminalStreams - the mux stream opener (absent before connect).
 * @param connected - whether the connection is established.
 * @param sessionId - the displayed Session.
 * @param onOpen - opens the dock terminal page focused on one identity.
 */
export function useTerminalOpener(
  terminalStreams: TerminalStreams | undefined,
  connected: boolean,
  sessionId: string | undefined,
  onOpen: (sessionId: string, terminalId: string) => void,
): void {
  const seenRef = useRef<TerminalSeenMap>(new Map())
  const onOpenRef = useRef(onOpen)
  onOpenRef.current = onOpen
  useEffect(() => {
    const openWatch = terminalStreams?.openTerminalWatch
    if (!connected || sessionId === undefined || openWatch === undefined) return
    const controller = new AbortController()
    let seen = seenRef.current.get(sessionId)
    if (seen === undefined) {
      seen = new Set()
      seenRef.current.set(sessionId, seen)
    }
    const seenSet = seen
    void (async () => {
      try {
        for await (const roster of openWatch.call(terminalStreams, sessionId, controller.signal)) {
          if (controller.signal.aborted) return
          for (const info of newAgentTerminals(roster, seenSet)) {
            seenSet.add(info.id)
            onOpenRef.current(sessionId, info.id)
          }
        }
      } catch (error) {
        if (controller.signal.aborted) return
        console.error('[terminal] roster watch failed:', error)
      }
    })()
    return () => { controller.abort() }
  }, [terminalStreams, connected, sessionId])
}
