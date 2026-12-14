/** The agent-preset settings section (9g; the dsh `ui-agent-preset`
 * AgentPresetSection reduced to fr's honest surface): the roster cards
 * (default badge + description + broken diagnostic), the "设为默认"
 * write through the `agent-preset-registry` settings namespace, and the
 * declared-composition viewer text.
 *
 * Two surfaces the dsh has that fr deliberately does not carry here:
 * the running-session switch lives in the session header flow (the
 * select remote stays available to it), and the Creator-mode entry
 * composes no fr carrier (PRD 19.2 条 52: no preset authoring). The
 * write takes effect at the next boot — fr has no live reconcile
 * (PRD 19.2 条 48), so the section says so instead of implying an
 * instant apply.
 */

import { useCallback, useEffect, useState, type JSX } from 'react'
import {
  agentPresetCompositions,
  agentPresetRoster,
  writeDefaultPreset,
  type AgentPresetComposition,
  type AgentPresetRow,
} from '../../../api/agent-presets.ts'
import type { RpcCaller } from '../../../transport/rpc.ts'

/** The section's read tri-state. */
type ViewState =
  | { readonly status: 'loading' }
  | { readonly status: 'error', readonly reason: string }
  | {
    readonly status: 'ready',
    readonly presets: readonly AgentPresetRow[],
    readonly compositions: readonly AgentPresetComposition[],
  }

/** The section's presentation inputs. */
export interface AgentPresetSectionProps {
  /** The rpc face (absent renders the loading state forever — honest:
   * no client, no read). */
  readonly rpc: RpcCaller | undefined
  /** Filters the coding presets (dsh ui-agent-preset/presentation). */
  readonly codingView: boolean
}

/** Render the preset roster section. */
export function AgentPresetSection({ rpc, codingView }: AgentPresetSectionProps): JSX.Element {
  const [state, setState] = useState<ViewState>({ status: 'loading' })
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState<string | undefined>(undefined)
  const [viewed, setViewed] = useState<string | undefined>(undefined)

  const load = useCallback(async (signal?: { aborted: boolean }) => {
    if (rpc === undefined) return
    try {
      const roster = await agentPresetRoster(rpc)
      const compositions = await agentPresetCompositions(rpc)
      if (signal?.aborted === true) return
      setState({ status: 'ready', presets: roster.presets, compositions })
    } catch (error) {
      if (signal?.aborted === true) return
      setState({ status: 'error', reason: error instanceof Error ? error.message : String(error) })
    }
  }, [rpc])

  useEffect(() => {
    const signal = { aborted: false }
    void load(signal)
    return () => { signal.aborted = true }
  }, [load])

  const makeDefault = useCallback(async (id: string) => {
    if (rpc === undefined || busy) return
    setBusy(true)
    setNotice(undefined)
    const failure = await writeDefaultPreset(rpc, id)
    setBusy(false)
    if (failure !== undefined) {
      setNotice(failure)
      return
    }
    // The landed write gets an explicit confirmation: the roster serves
    // the activation-time registry snapshot (PRD 19.2 条 48 — fr has no
    // live reconcile), so the reload below cannot reflect the new
    // default; without this line the success is indistinguishable from
    // a refusal.
    setNotice(`已写入「${id}」为默认 preset；重启后生效`)
    await load({ aborted: false })
  }, [rpc, busy, load])

  const viewedComposition = state.status === 'ready' && viewed !== undefined
    ? state.compositions.find((composition) => composition.id === viewed)
    : undefined

  return (
    <div className="settingsSection">
      <div className="settingsSectionHead">
        <h2 className="settingsSectionTitle">Agent preset</h2>
        <p className="settingsSectionDesc">
          决定新会话运行的工具集与呈现模式；设为默认写入设置文档，下次启动生效
        </p>
      </div>
      {state.status === 'error'
        ? (
            <div className="settingsFields">
              <span className="settingsUnavailable" role="status">{state.reason}</span>
            </div>
          )
        : state.status === 'loading'
          ? (
              <div className="settingsFields">
                <span className="settingsUnavailable" role="status">正在读取 preset 名册…</span>
              </div>
            )
          : (
              <div className="settingsFields">
                {notice !== undefined
                  ? <p className="settingsUnavailable" role="alert">{notice}</p>
                  : null}
                <div className="invCards" style={{ display: 'grid', gap: '8px' }}>
                  {state.presets.filter(preset => codingView || !['ptc', 'minimal'].includes(preset.id)).map((preset) => {
                    const composition = state.compositions.find((row) => row.id === preset.id)
                    const rows = composition?.rows ?? []
                    const enabledRows = rows.filter((row) => row.enabled).length
                    return (
                      <div key={preset.id} className="invCard" data-agent-preset-id={preset.id}>
                        <div className="invCardContent">
                          <div className="invCardMainRow">
                            <span className="invCardTitle" title={preset.id}>
                              {preset.name ?? preset.id}
                            </span>
                            <span className="invPhaseDot">
                              {preset.broken !== undefined
                                ? '损坏'
                                : preset.isDefault === true ? '默认' : '可选'}
                            </span>
                          </div>
                          <div className="invCardDescription">
                            {preset.broken !== undefined
                              ? preset.broken
                              : preset.description !== undefined
                                ? preset.description
                                : `${String(rows.length)} 行 · ${String(enabledRows)} 启用`}
                          </div>
                          <div className="invCardMeta">
                            <code className="invCardIdentity">
                              {rows.map((row) => row.moduleName).join(' · ')}
                            </code>
                          </div>
                          <div style={{ marginTop: '8px', display: 'flex', gap: '8px' }}>
                            <button
                              type="button"
                              className="planCardOpen"
                              disabled={busy || preset.isDefault === true || preset.broken !== undefined}
                              onClick={() => { void makeDefault(preset.id) }}
                            >
                              {preset.isDefault === true ? '当前默认' : '设为默认'}
                            </button>
                            <button
                              type="button"
                              className="planCardOpen"
                              onClick={() => { setViewed(viewed === preset.id ? undefined : preset.id) }}
                            >
                              {viewed === preset.id ? '收起组合' : '查看组合'}
                            </button>
                          </div>
                          {viewed === preset.id
                            ? (
                                <div className="invCardMeta" style={{ marginTop: '8px' }}>
                                  <code className="invCardIdentity">
                                    {rows.length === 0
                                      ? '（空组合或损坏）'
                                      : rows.map((row) =>
                                          `${row.moduleName}${row.enabled ? '' : '（停用）'}`,
                                        ).join(' · ')}
                                  </code>
                                </div>
                              )
                            : null}
                        </div>
                      </div>
                    )
                  })}
                </div>
                {viewedComposition !== undefined && viewedComposition.broken !== undefined
                  ? <p className="settingsUnavailable">{viewedComposition.broken}</p>
                  : null}
              </div>
            )}
    </div>
  )
}
