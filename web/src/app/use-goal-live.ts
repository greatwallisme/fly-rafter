import type { GoalViewValue, WebClient } from '../api/index.ts'
import type { AppStore } from '../state/app-store.ts'
import { useCallback, useEffect, useState } from 'react'

export interface useGoalLiveInput {
  appStore: AppStore
  clientRef: import('react').MutableRefObject<WebClient | undefined>
  connected: boolean
  created: boolean
  selectedId: string | undefined
}

/** Live goal activation state and the `goal/activation-changed` subscription. */
export function useGoalLive(input: useGoalLiveInput) {
  const { appStore, clientRef, connected, created, selectedId } = input

  const [goalLive, setGoalLive] = useState<{
    goal: GoalViewValue | null | undefined
    activation: 'armed' | 'disarmed' | undefined
  }>({ goal: undefined, activation: undefined })
  const refreshGoalLive = useCallback(async (sessionId: string): Promise<void> => {
    const client = clientRef.current
    if (client === undefined) return
    try {
      const reply = await client.interactions.goalsGet({ agentId: sessionId })
      setGoalLive({ goal: reply.goal, activation: reply.goal?.activation })
    } catch {
      // The live read is advisory: a refusal leaves the current snapshot
      // unchanged (the dsh activation-source catch arm).
    }
  }, [clientRef])
  useEffect(() => {
    if (selectedId !== undefined && connected) void refreshGoalLive(selectedId)
  }, [selectedId, connected, refreshGoalLive])

  // The `goal/activation-changed` subscription: the registry routes the row
  // to the timeline sink; this consumer refreshes the activation badge in
  // place (the dsh activation-source onActivation arm).
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined) return
    client.setTimelineSink((event, args) => {
      if (event !== 'goal/activation-changed') return
      const payload = args[0] as
        | { sessionId?: string, goal?: { id: string, revision: number, activation: 'armed' | 'disarmed' } }
        | undefined
      if (payload === undefined || payload.sessionId !== appStore.getSnapshot().sessions.selectedId) return
      // The dsh GoalDock gate: the edge overlays only the exact goal
      // identity it names; a mismatch (a newer revision from another
      // mutator) leaves the badge undefined until the next live read.
      setGoalLive((current) => {
        if (payload.goal === undefined) {
          // The clear edge: the badge clears and the durable value follows
          // (the next create re-reads through refreshGoalLive).
          return { goal: null, activation: undefined }
        }
        const matches = current.goal?.id === payload.goal.id
          && current.goal?.revision === payload.goal.revision
        return matches
          ? { goal: current.goal, activation: payload.goal.activation }
          : { goal: current.goal, activation: undefined }
      })
      // A clear (or a mismatched edge) re-reads the live value so a fresh
      // create is not missed until the next selection change.
      if (payload.goal === undefined) {
        const sessionId = appStore.getSnapshot().sessions.selectedId
        if (sessionId !== undefined) void refreshGoalLive(sessionId)
      }
    })
    return () => { client.setTimelineSink(undefined) }
  }, [appStore, clientRef, created, refreshGoalLive])

  return { goalLive, refreshGoalLive, setGoalLive }
}
