import { agentPresetSelect } from '../api/agent-presets.ts'
import type { WebClient } from '../api/index.ts'
import { ApiError } from '../api/index.ts'
import { useChatPreferences } from '../components/chat-preferences.ts'
import type { AppStore } from '../state/app-store.ts'
import { useCallback, useEffect, useMemo, useState } from 'react'

export interface useSessionPresetsInput {
  appStore: AppStore
  clientRef: import('react').MutableRefObject<WebClient | undefined>
  presetOptions: readonly { readonly id: string; readonly name?: string; readonly description?: string; readonly isDefault?: boolean; }[] | undefined
  refreshSessions: () => Promise<void>
  scheduleRpc: import('../transport/rpc.ts').RpcCaller
}

/** New-session preset staging, preference filtering, and session creation. */
export function useSessionPresets(input: useSessionPresetsInput) {
  const { appStore, clientRef, presetOptions, refreshSessions, scheduleRpc } = input

  const [stagedPreset, setStagedPreset] = useState<string | undefined>(undefined)
  const preferences = useChatPreferences()
  useEffect(() => {
    if (!preferences.codingView && ['ptc', 'minimal'].includes(stagedPreset ?? '')) setStagedPreset(undefined)
  }, [preferences.codingView, stagedPreset])
  const visiblePresetOptions = useMemo(() => presetOptions?.filter(preset => preferences.codingView || !['ptc', 'minimal'].includes(preset.id)), [presetOptions, preferences.codingView])
  const pickStagedPreset = useCallback((presetId: string) => {
    // The dsh seat-store applies the pick to the selected blank session
    // (agentPresets.select); with no session selected it stages the next
    // New Session instead.
    const selected = appStore.getSnapshot().sessions.selectedId
    if (selected !== undefined) {
      void agentPresetSelect(scheduleRpc, selected, presetId)
        .then(() => { appStore.toast(`会话 preset 已切换：${presetId}`) })
        .catch((error: unknown) => {
          appStore.toast(error instanceof Error ? error.message : String(error))
        })
      return
    }
    setStagedPreset(presetId)
    appStore.toast(`新会话将使用 preset：${presetId}`)
  }, [appStore, scheduleRpc])

  const newSession = useCallback(async (agentPreset?: string, workspaceId?: string) => {
    const client = clientRef.current
    // Every non-success arm raises (after its toast): the workspace picker's
    // pending echo reverts only on a rejection, so a silent resolve would
    // latch the picked workspace with no session behind it.
    if (client === undefined) {
      appStore.toast('连接尚未就绪，暂无法创建会话')
      throw new Error('web client unavailable')
    }
    // The hero seat's staged composition (D64) is the default the button
    // consumes; an explicit argument (none left post-D64) still wins. A
    // picked workspace names the session's cwd (WEB-05: the dsh
    // `connectBlank` create arm `sessions.create({ workspaceId })`).
    const composed = agentPreset ?? stagedPreset
    try {
      const createdSession = await client.sessions.create({
        ...(composed === undefined ? {} : { agentPreset: composed }),
        ...(workspaceId === undefined ? {} : { workspaceId }),
      })
      // The pick is consumed only once the compose succeeded (a failed
      // create keeps it for the retry).
      setStagedPreset(undefined)
      const sessionId = typeof createdSession.sessionId === 'string'
        ? createdSession.sessionId
        : undefined
      if (sessionId === undefined) {
        appStore.toast('创建应答缺少会话 id')
        throw new Error('session/create reply carried no session id')
      }
      appStore.selectSession(sessionId)
      await refreshSessions()
    } catch (error) {
      const reason = error instanceof ApiError ? `${error.code}: ${error.message}` : String(error)
      appStore.toast(reason)
      // The picker's pending echo reverts only when the caller learns the
      // create failed — re-raise after the toast (the dsh pick handler's
      // catch reverts the pending workspace on the rejection).
      throw error
    }
  }, [appStore, clientRef, refreshSessions, stagedPreset])

  return {
    newSession,
    pickStagedPreset,
    preferences,
    setStagedPreset,
    stagedPreset,
    visiblePresetOptions,
  }
}
