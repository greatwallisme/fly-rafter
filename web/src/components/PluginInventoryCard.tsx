/** The plugin inventory settings card (W5-e-3; the sample's fourth
 * `pmCardRow` transcribed value-for-value from
 * `doc/appendix-web-sample/index.html` and `roster.css` —
 * `invSection`/`invSectionHead`/`invStatus`/`invCatalog`/`invSearch`/
 * `invCards`/`invCard`/`invCardContent`/`invCardMainRow`/`invCardTitle`/
 * `invPhaseDot`/`invCardDescription`/`invCardMeta`/`invCardIdentity`).
 *
 * The card reads the real `pluginInventory.list` face (the assembled
 * patch-view rows of the running profile). The loading, empty, failure, and
 * ready states render honestly: no skeleton row fabricates a plugin, and a
 * failed read surfaces its reason instead of an empty list. The install and
 * remove family is absent by construction — fr has no npm carrier (PRD 19.2
 * items 26/31), so the card never advertises an install affordance.
 */

import { useCallback, useEffect, useMemo, useState, type JSX } from 'react'
import {
  inventoryCounts,
  inventoryMatches,
  pluginInventoryList,
  type PluginAgentPresetGroup,
  type PluginInventoryEntry,
  type PluginInventorySnapshot,
} from '../api/plugins.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The inventory read's tri-state (the dsh `ViewState`). */
type ViewState =
  | { readonly status: 'loading' }
  | { readonly status: 'error', readonly reason: string }
  | { readonly status: 'ready', readonly snapshot: PluginInventorySnapshot }

/** The card's presentation inputs. */
export interface PluginInventoryCardProps {
  /** The rpc face for the inventory read (absent renders the loading state
   * forever, which is honest: no client, no read). */
  readonly rpc: RpcCaller | undefined
}

/** The search glyph (the sample's `invSearchIcon`). */
function SearchIcon(): JSX.Element {
  return (
    <svg
      className="invSearchIcon"
      width="14"
      height="14"
      viewBox="0 0 14 14"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.3"
      aria-hidden="true"
    >
      <circle cx="6.2" cy="6.2" r="3.9" />
      <path d="m9.4 9.4 2.6 2.6" strokeLinecap="round" />
    </svg>
  )
}

/** One row's state dot: the sample uses `stateDot dotRunning` for an enabled
 * row and `dotIdle` for a disabled one (the sample's `W1-d 待落` arm is a
 * placeholder; fr maps every non-enabled row to idle, never a fabricated
 * phase). */
function rowDotClass(entry: PluginInventoryEntry): string {
  return entry.enabled ? 'stateDot dotRunning' : 'stateDot dotIdle'
}

/** One plugin card (the sample's `invCard`). */
function InventoryEntryCard({ entry }: { readonly entry: PluginInventoryEntry }): JSX.Element {
  return (
    <div className="invCard" data-plugin-entry={entry.entryId}>
      <div className="invCardContent">
        <div className="invCardMainRow">
          <span className="invCardTitle" title={entry.moduleName}>{entry.moduleName}</span>
          <span className="invPhaseDot">
            <span className={rowDotClass(entry)} aria-hidden="true" />
            {entry.enabled ? '启用' : '停用'}
          </span>
        </div>
        <div className="invCardDescription">
          {entry.enabled ? '装配行已启用（重启生效）' : '装配行已停用（重启生效）'}
        </div>
        <div className="invCardMeta">
          <code className="invCardIdentity">{entry.entryId}</code>
        </div>
      </div>
    </div>
  )
}

/** One agent-preset group card (the dsh `AgentPresetPluginGroup` fr
 * shape): identity + default/broken badges beside the row list. */
function PresetGroupCard({ preset }: { readonly preset: PluginAgentPresetGroup }): JSX.Element {
  const enabledRows = preset.rows.filter((row) => row.enabled).length
  return (
    <div className="invCard" data-agent-preset-id={preset.id} style={{ width: '100%' }}>
      <div className="invCardContent">
        <div className="invCardMainRow">
          <span className="invCardTitle" title={preset.id}>{preset.name ?? preset.id}</span>
          <span className="invPhaseDot">
            {preset.broken !== undefined ? '损坏' : preset.isDefault === true ? '默认' : '可选'}
          </span>
        </div>
        <div className="invCardDescription">
          {preset.broken !== undefined
            ? preset.broken
            : `${String(preset.rows.length)} 行 · ${String(enabledRows)} 启用`}
        </div>
        <div className="invCardMeta">
          <code className="invCardIdentity">
            {preset.rows.map((row) => row.moduleName).join(' · ')}
          </code>
        </div>
      </div>
    </div>
  )
}

/** The plugin inventory card (the settings page's plugin section). */
export function PluginInventoryCard({ rpc }: PluginInventoryCardProps): JSX.Element {
  const [state, setState] = useState<ViewState>({ status: 'loading' })
  const [query, setQuery] = useState('')
  const [request, setRequest] = useState(0)

  useEffect(() => {
    if (rpc === undefined) return
    let current = true
    setState({ status: 'loading' })
    void pluginInventoryList(rpc).then(
      (snapshot) => { if (current) setState({ status: 'ready', snapshot }) },
      (error: unknown) => {
        if (!current) return
        const reason = error instanceof Error ? error.message : String(error)
        setState({ status: 'error', reason })
      },
    )
    return () => { current = false }
  }, [rpc, request])

  const retry = useCallback(() => { setRequest((value) => value + 1) }, [])

  const entries = state.status === 'ready' ? state.snapshot.entries : []
  const presets = state.status === 'ready' ? state.snapshot.agentPresets : []
  const counts = useMemo(() => inventoryCounts(entries), [entries])
  const filtered = useMemo(
    () => entries.filter((entry) => inventoryMatches(entry, query)),
    [entries, query],
  )

  return (
    <div className="card pmCardRow">
      <div className="cardMain" style={{ width: '100%' }}>
        <div className="invSectionHead">
          <div>
            <div className="titleRow"><span className="cardTitle">插件</span></div>
            <div className="cardDesc">
              fr 装配行只读快照；安装/移除按 PRD 19.2 条 26 返回结构化拒绝（无 npm 载体）
            </div>
          </div>
          <span className="invStatus">
            {state.status === 'ready'
              ? `${String(counts.total)} 行 · ${String(counts.enabled)} 启用`
              : state.status === 'error' ? '读取失败' : '读取中…'}
          </span>
        </div>
        {state.status === 'error'
          ? (
              <div className="invCatalog" style={{ marginTop: '12px' }}>
                <span className="invStatus" role="status">{state.reason}</span>
                <button type="button" className="planCardOpen" onClick={retry}>重试</button>
              </div>
            )
          : state.status === 'loading'
            ? (
                <div className="invCatalog" style={{ marginTop: '12px' }}>
                  <span className="invStatus" role="status">正在读取装配行…</span>
                </div>
              )
            : (
                <div className="invCatalog" style={{ marginTop: '12px' }}>
                  <label className="invSearch">
                    <SearchIcon />
                    <input
                      type="search"
                      placeholder="搜索插件"
                      aria-label="搜索插件"
                      value={query}
                      onChange={(event) => { setQuery(event.currentTarget.value) }}
                    />
                  </label>
                  {counts.total === 0
                    ? <span className="invStatus">当前装配没有可见的插件行</span>
                    : filtered.length === 0
                      ? <span className="invStatus">没有匹配的插件</span>
                      : (
                          <div className="invCards">
                            {filtered.map((entry) => (
                              <InventoryEntryCard key={entry.entryId} entry={entry} />
                            ))}
                          </div>
                        )}
                  {presets.length > 0
                    ? (
                        <div style={{ marginTop: '16px' }}>
                          <div className="titleRow" style={{ marginBottom: '8px' }}>
                            <span className="cardTitle">Agent preset 组合</span>
                          </div>
                          <div className="invCards">
                            {presets.map((preset) => (
                              <PresetGroupCard key={preset.id} preset={preset} />
                            ))}
                          </div>
                        </div>
                      )
                    : null}
                </div>
              )}
      </div>
    </div>
  )
}
