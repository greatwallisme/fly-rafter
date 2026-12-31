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
  type AgentPresetCompositionRow,
  type AgentPresetRow,
} from '../../../api/agent-presets.ts'
import type { RpcCaller } from '../../../transport/rpc.ts'

/** Localized display copy for the shipped presets (the dsh
 * `presetDisplayText` built-in dictionary; fr's bundle carries English
 * names/descriptions, so the UI resolves the shipped ids to Chinese). */
const BUILT_IN_PRESET_COPY: Readonly<Record<string, { readonly name: string, readonly description: string }>> = {
  standard: { name: '标准模式', description: '处理代码、文件和资料，适合大多数任务。Agent 会按需使用检索、编辑和终端等工具。' },
  chat: { name: '聊天模式', description: '接近 DeepSeek 网页端的对话体验：按需联网搜索、阅读链接后作答。不读写文件，也不运行命令。' },
  ptc: { name: 'PTC 模式', description: '包含标准模式的所有能力，更适合批量调用工具，并对结果进行筛选、整理、去重、统计或汇总的任务。' },
  minimal: { name: '极简模式', description: 'Agent 使用终端和图片读取工具，并支持上下文压缩，适合测试和对比其基础表现。' },
  cordis: { name: '创造模式', description: '用对话定制 Fly Rafter：让 Agent 编写插件，添加新功能或界面；也能组合工具和提示词，创建自己的模式。' },
}

/** Friendly names for the composition rows' module ids. */
const MODULE_DISPLAY_NAMES: Readonly<Record<string, string>> = {
  'fr-time-context': '时间上下文',
  'fr-shell': 'Shell',
  'fr-tools': '文件工具',
  'fr-tools-builtin': '内置工具',
  'fr-tools-builtin/cordis': 'Cordis 工具',
  'fr-ptc': 'PTC',
  'fr-compaction': '上下文压缩',
  'fr-commands': '斜杠命令',
  'fr-subagent': '子代理',
  'fr-workflow-ptc': 'Workflow',
  'fr-tool-workflow': 'Workflow 工具',
  'fr-agent-preset': 'Agent preset',
  'fr-agent-preset/presentation': 'Preset 呈现',
  'cordis:group': '分组',
}

/** Resolve one preset's display copy: shipped ids use the localized
 * dictionary, user-authored presets keep their own metadata. */
export function presetDisplay(preset: AgentPresetRow): { readonly name: string, readonly description?: string } {
  const builtIn = BUILT_IN_PRESET_COPY[preset.id]
  if (builtIn !== undefined) return builtIn
  return {
    name: preset.name ?? preset.id,
    ...(preset.description === undefined ? {} : { description: preset.description }),
  }
}

/** Deduplicate the composition rows by display name; a module that appears
 * both enabled and disabled counts as enabled (the dsh composition is a
 * multiset of mounts, the card shows the distinct capabilities). */
export function compositionDisplayRows(
  rows: readonly AgentPresetCompositionRow[],
): readonly { readonly name: string, readonly enabled: boolean }[] {
  const byName = new Map<string, boolean>()
  for (const row of rows) {
    const name = MODULE_DISPLAY_NAMES[row.moduleName] ?? row.moduleName
    byName.set(name, (byName.get(name) ?? false) || row.enabled)
  }
  return [...byName].map(([name, enabled]) => ({ name, enabled }))
}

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
                    const display = presetDisplay(preset)
                    const displayRows = compositionDisplayRows(rows)
                    const enabledRows = displayRows.filter((row) => row.enabled).length
                    return (
                      <div key={preset.id} className="invCard" data-agent-preset-id={preset.id}>
                        <div className="invCardContent">
                          <div className="invCardMainRow">
                            <span className="invCardTitle" title={preset.id}>
                              {display.name}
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
                              : display.description !== undefined
                                ? display.description
                                : `${String(displayRows.length)} 项 · ${String(enabledRows)} 启用`}
                          </div>
                          <div className="invCardMeta">
                            <code className="invCardIdentity">
                              {displayRows.map((row) => row.name).join(' · ')}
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
                                    {displayRows.length === 0
                                      ? '（空组合或损坏）'
                                      : displayRows.map((row) =>
                                          `${row.name}${row.enabled ? '' : '（停用）'}`,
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
