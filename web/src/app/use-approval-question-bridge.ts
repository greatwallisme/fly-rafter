import type { WebClient } from '../api/index.ts'
import { attachWaitRemainingMs } from '../api/user-questions.ts'
import type { AppStore } from '../state/app-store.ts'
import { domainError } from '../api/errors.ts'
import { useProjection } from '../state/hooks.ts'
import type { WaterfallDelivery } from '../transport/index.ts'
import { useCallback, useEffect } from 'react'



export interface useApprovalQuestionBridgeInput {
  appStore: AppStore
  clientRef: import("react").MutableRefObject<WebClient | undefined>
  created: boolean
  selectedId: string | undefined
}

export function useApprovalQuestionBridge(input: useApprovalQuestionBridgeInput) {
  const { appStore, clientRef, created, selectedId } = input

  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined) return
    client.setWaterfallCards((delivery: WaterfallDelivery) => {
      if (delivery.event === 'approval/request') {
        appStore.putApproval({
          eventId: delivery.eventId,
          request: delivery.request,
          settled: undefined,
          reply: (outcome) => { delivery.reply(outcome) },
        })
        const onAbort = () => {
          appStore.settleApproval(delivery.eventId, 'unavailable')
        }
        if (delivery.signal.aborted) onAbort()
        else delivery.signal.addEventListener('abort', onAbort, { once: true })
        return
      }
      if (delivery.event === 'user-questions/request') {
        appStore.putQuestion({
          eventId: delivery.eventId,
          request: delivery.request,
          settled: undefined,
          reply: (outcome) => { delivery.reply(outcome) },
        })
        const onAbort = () => {
          appStore.settleQuestion(delivery.eventId, 'unavailable')
        }
        if (delivery.signal.aborted) onAbort()
        else delivery.signal.addEventListener('abort', onAbort, { once: true })
      }
    })
    return () => { client.setWaterfallCards(undefined) }
  }, [appStore, created])

  const answerApproval = useCallback(async (eventId: string, decision: 'allowed-once' | 'rejected'): Promise<void> => {
    const card = appStore.getSnapshot().approvals.find((row) => row.eventId === eventId)
    if (card?.reply === undefined) throw domainError('approval/no-delivery', 'approval has no delivery to answer')
    try {
      card.reply({ kind: 'result', value: { answer: decision } })
      appStore.settleApproval(eventId, decision)
    } catch (error) {
      appStore.settleApproval(eventId, 'unavailable')
      appStore.toast('approval: the answer could not be delivered')
      throw error
    }
  }, [appStore])

  const answerQuestion = useCallback(async (eventId: string, answers: readonly { id: string, selected: string[], custom?: string }[]): Promise<void> => {
    const card = appStore.getSnapshot().questions.find((row) => row.eventId === eventId)
    if (card?.reply === undefined) throw domainError('question/no-delivery', 'question has no delivery to answer')
    try {
      card.reply({ kind: 'result', value: { answers } })
      appStore.settleQuestion(eventId, 'answered')
    } catch (error) {
      appStore.settleQuestion(eventId, 'unavailable')
      appStore.toast('question: the answer could not be delivered')
      throw error
    }
  }, [appStore])

  const questionProjection = useProjection(selectedId, 'userQuestions')
  const resolveQuestionCallId = useCallback((questions: readonly { id: string; question: string }[]): string | undefined => {
    if (typeof questionProjection !== 'object' || questionProjection === null) return undefined
    const active = (questionProjection as { active?: unknown }).active
    if (!Array.isArray(active)) return undefined
    const signature = questions.map((item) => item.id).join('\u0000')
    for (const row of active) {
      if (typeof row !== 'object' || row === null) continue
      const candidate = row as { callId?: unknown; questions?: unknown }
      if (typeof candidate.callId !== 'string' || !Array.isArray(candidate.questions)) continue
      const ids = candidate.questions.map((q) => (typeof q === 'object' && q !== null ? String((q as { id?: unknown }).id ?? '') : '')).join('\u0000')
      if (ids === signature) return candidate.callId
    }
    return undefined
  }, [questionProjection])
  const attachQuestionWait = useCallback(async (callId: string): Promise<number | undefined> => {
    const client = clientRef.current
    if (client === undefined || selectedId === undefined) return undefined
    const controller = new AbortController()
    try {
      return await attachWaitRemainingMs(client.mux, selectedId, callId, controller.signal)
    } finally {
      controller.abort()
    }
  }, [selectedId])

  return {
    answerApproval,
    answerQuestion,
    attachQuestionWait,
    questionProjection,
    resolveQuestionCallId,
  }
}
