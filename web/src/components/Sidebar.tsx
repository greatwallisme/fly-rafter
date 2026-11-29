/** The sidebar column (W1-e-3; sample `sidebarCol`/`sbRoot` DOM transcribed).
 *
 * The brand/new-session rows and the workspace browser seat are the sample's
 * geometry; the session rows inside come from `SessionList`. The panel list
 * renders the rows this build can draw: chat, terminal (W4-c), and settings
 * (W5-e-0c). The panel faces arrive slice by slice — an entry exists only
 * once its view does (the sample-fidelity rule: no invented entries).
 */

import { useMemo, type JSX } from 'react'
import type { SessionSummaryRow } from '../api/rpc.ts'
import { SessionList } from './SessionList.tsx'
import { WorkspaceGroups, useWorkspaceBaseline } from './WorkspaceGroups.tsx'
import { createWebConnectionRpc } from '../api/index.ts'
import type { RowActions } from './session-actions/rows.tsx'
import type { RowMembership } from '../api/session-row-menu.tsx'

/** The center-column faces the sidebar can select. */
export type SidebarPanel = 'chat' | 'terminal' | 'settings'

/** The sidebar's presentation inputs. */
export interface SidebarProps {
  readonly rows: readonly SessionSummaryRow[]
  readonly selectedId: string | undefined
  readonly error: string | undefined
  readonly onSelect: (sessionId: string) => void
  /** The new-session trigger; the argument is the preset to compose (the
   * staged hero choice — the backend resolves the roster default when
   * absent). */
  readonly onNewSession: (agentPreset?: string) => void
  /** The preset roster for the staged new-session seat (9g; absent keeps
   * the plain new-session button without a preset menu). */
  readonly presetOptions?: readonly { readonly id: string, readonly name?: string }[]
  readonly onSearch: ((query: string) => void) | undefined
  /** The right-side face toggle (W4-c terminal page row; W5-e-0c settings
   * page row; absent keeps the chat-only nav). */
  readonly panel?: SidebarPanel
  readonly onPanel?: (panel: SidebarPanel) => void
  /** The row action callbacks (W6-c). Absent keeps the plain rows. */
  readonly rowActions?: RowActions
  /** The per-row menu renderer (built by the app from the baseline facts). */
  readonly rowMenu?: (row: SessionSummaryRow, membership: RowMembership) => JSX.Element
}

/** The sidebar column. */
export function Sidebar(props: SidebarProps): JSX.Element {
  // The workspace groups face (W4-a): one baseline read per mount; a
  // refusal leaves the flat list intact (capability absence). The rpc face
  // must be memoized: `useWorkspaceBaseline`'s refresh is keyed on it, so a
  // fresh object per render re-runs the effect forever (an unthrottled
  // `workspace/baseline` loop that starves the event loop — the defect this
  // lane caught when a prompt never started its turn).
  const rpc = useMemo(() => createWebConnectionRpc(), [])
  const { baseline } = useWorkspaceBaseline(rpc)
  // A subagent child never becomes a sidebar row (the dsh `sessionVisible`):
  // the backend lists children so their parent titles resolve and so a child
  // can be addressed, and the catalogue's dropdown is the only way in.
  const ordinaryRows = props.rows.filter((row) => row.origin !== 'subagent')
  const visibleIds = new Set(ordinaryRows.map((row) => row.sessionId))
  return (
    <div className="sidebarCol">
      <div className="sbRoot" id="sidebarRoot">
        <div className="logoRow" id="logoRow">
          <button type="button" className="brand brandWide" id="brandNewSession" aria-label="新会话" onClick={() => { props.onNewSession() }}>
            <span className="brandIdentity" aria-hidden="true">
              <span className="brandMark">
                <svg width="24" height="24" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path d="M22.4 0.57c-0.26-0.09-0.33 0.15-0.46 0.28-0.05 0.05-0.09 0.1-0.12 0.15-0.31 0.42-0.7 0.72-1.24 0.77-0.76 0.1-1.37 0.48-1.88 1.19-0.18-0.73-0.6-1.12-1.2-1.33-0.31-0.12-0.63-0.25-0.85-0.56-0.16-0.23-0.2-0.48-0.28-0.74-0.05-0.15-0.1-0.31-0.26-0.33-0.18-0.03-0.25 0.13-0.32 0.27-0.28 0.55-0.4 1.16-0.39 1.78 0.03 1.38 0.61 2.48 1.78 3.23 0.14 0.08 0.17 0.17 0.13 0.3-0.07 0.28-0.16 0.56-0.25 0.83-0.05 0.18-0.13 0.22-0.32 0.15-0.65-0.26-1.2-0.65-1.69-1.12-0.83-0.8-1.57-1.68-2.51-2.37-0.22-0.16-0.44-0.31-0.66-0.46-0.95-0.92 0.12-1.68 0.37-1.77 0.26-0.09 0.09-0.42-.75-0.41-0.84 0-1.61 0.29-2.59 0.66-0.15 0.06-0.3 0.1-0.45 0.13-0.89-0.17-1.82-0.2-2.78-0.1-1.82 0.21-3.27 1.06-4.34 2.53C-0.22 5.41-0.52 7.42-0.15 9.51c0.39 2.2 1.51 4.03 3.24 5.45 1.79 1.48 3.86 2.21 6.21 2.07 1.43-0.08 3.02-0.27 4.82-1.79 0.45 0.23 0.93 0.31 1.72 0.38 0.61 0.06 1.19-0.03 1.65-0.12 0.7-0.15 0.66-0.81 0.4-0.93-2.08-0.97-1.62-0.58-2.03-0.9 1.05-1.25 2.67-3.47 3.21-6.58 0.06-0.39 0.12-0.92 0.11-1.23-0.01-0.19 0.03-0.26 0.22-0.31 0.52-0.14 1.01-0.38 1.45-0.75 1.24-0.98 1.63-2.25 1.58-3.71-0.01-0.22-0.06-0.44-0.31-0.53ZM11.18 14.45c-2.02-1.72-3-2.36-3.4-2.38-0.38-0.02-0.31 0.44-0.23 0.74 0.09 0.3 0.2 0.51 0.36 0.77 0.11 0.18 0.19 0.43-0.11 0.58-0.65 0.33-1.78-0.35-1.83-0.39-1.32-0.92-2.41-2-3.18-3.4-0.75-1.34-1.19-2.79-1.26-4.32-0.02-0.38 0.09-0.51 0.46-0.58 0.49-0.09 0.99-0.11 1.48-0.04 2.05 0.3 3.81 1.24 5.27 2.89 0.84 0.97 1.47 2.1 2.13 3.17 0.69 1.1 1.44 2.11 2.39 2.92 0.34 0.3 0.6 0.52 0.86 0.67-0.77 0.09-2.06 0.1-2.94-0.44l0 0.01Z" />
                  <circle cx="12.14" cy="8.26" r="0.3" />
                </svg>
              </span>
              <span className="brandName">Fly Rafter</span>
            </span>
          </button>
          <button type="button" className="iconButton toggle" id="sidebarToggle" aria-label="收起侧边栏">
            <svg className="panelIcon" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
              <rect x="1.5" y="2.5" width="13" height="11" rx="2" />
              <path d="M6 2.5v11" />
            </svg>
          </button>
        </div>

        <button type="button" className="newSession" id="newSessionBtn" onClick={() => { props.onNewSession() }}>
          <span className="newSessionLabelMask"><span className="newSessionContent">
            <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
              <path d="M7 2.5v9M2.5 7h9" strokeLinecap="round" />
            </svg>
            <span className="newSessionLabel newSessionLabelWide">新会话</span>
          </span></span>
          <span className="newSessionShortcut" aria-hidden="true"><kbd className="keyCap">⌘</kbd><kbd className="keyCap">N</kbd></span>
        </button>

        {props.presetOptions !== undefined && props.presetOptions.length > 0
          ? (
              <div className="panelList" role="group" aria-label="新会话 preset（点击即以该 preset 创建）">
                {props.presetOptions.map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    className="panelRow"
                    data-agent-preset={preset.id}
                    onClick={() => { props.onNewSession(preset.id) }}
                  >
                    <span className="panelLabel">{preset.name ?? preset.id}</span>
                  </button>
                ))}
              </div>
            )
          : null}

        <nav className="panelList" aria-label="全局面板">
          <button
            type="button"
            className={`panelRow${(props.panel ?? 'chat') === 'chat' ? ' panelActive' : ''}`}
            data-panel="chat"
            aria-current={(props.panel ?? 'chat') === 'chat' ? 'page' : undefined}
            onClick={() => props.onPanel?.('chat')}
          >
            <span className="panelGlyph" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M13.5 8.2c0 2.7-2.46 4.8-5.5 4.8-.62 0-1.22-.09-1.78-.26L3 14l.62-2.1C2.6 11.05 2 9.7 2 8.2 2 5.5 4.46 3.4 7.5 3.4s6 2.1 6 4.8Z" strokeLinejoin="round" /></svg>
            </span>
            <span className="panelTitle wide">对话</span>
          </button>
          <button
            type="button"
            className={`panelRow${props.panel === 'terminal' ? ' panelActive' : ''}`}
            data-panel="terminal"
            aria-current={props.panel === 'terminal' ? 'page' : undefined}
            onClick={() => props.onPanel?.('terminal')}
          >
            <span className="panelGlyph" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4A1.5 1.5 0 0 1 4 2.5h8A1.5 1.5 0 0 1 13.5 4v8A1.5 1.5 0 0 1 12 13.5H4A1.5 1.5 0 0 1 2.5 12Z" strokeLinejoin="round" /><path d="m4.5 6 2 2-2 2M8 10.5h3.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
            </span>
            <span className="panelTitle wide">终端</span>
          </button>
        </nav>

        <div className="regionArea">
          <div className="wbRoot" id="wbRoot">
            <div className="sectionHeader">
              <span className="sectionLabel">工作区</span>
              <div className="searchSlot searchSlotExpanded">
                <div className="search searchExpanded" />
              </div>
            </div>
            <div className="listArea">
              <div className="treeBody">
                <SessionList
                  rows={ordinaryRows}
                  selectedId={props.selectedId}
                  error={props.error}
                  onSelect={props.onSelect}
                  onSearch={props.onSearch}
                  rowMenu={props.rowMenu === undefined
                    ? undefined
                    : (row) => props.rowMenu?.(
                      row,
                      {
                        pinned: baseline?.pinnedSessionIds.includes(row.sessionId) ?? false,
                        archived: baseline?.archivedSessionIds.includes(row.sessionId) ?? false,
                      },
                    )}
                  workspaceGroups={
                    baseline === undefined ? undefined : (
                      <WorkspaceGroups
                        baseline={baseline}
                        selectedId={props.selectedId}
                        onSelect={props.onSelect}
                        visibleSessionIds={visibleIds}
                      />
                    )
                  }
                />
                <div className="fade" aria-hidden="true" />
              </div>
            </div>
          </div>
        </div>

        <div className="footArea">
          <div className="footerActions" />
          <div className="settingsArea">
            <button
              type="button"
              className={`panelRow${props.panel === 'settings' ? ' panelActive' : ''}`}
              data-panel="settings"
              aria-current={props.panel === 'settings' ? 'page' : undefined}
              style={{ width: '100%' }}
              onClick={() => props.onPanel?.('settings')}
            >
              <span className="panelGlyph" aria-hidden="true">
                <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="8" cy="8" r="2.2" /><path d="M8 1.8v1.8M8 12.4v1.8M1.8 8h1.8M12.4 8h1.8M3.6 3.6l1.3 1.3M11.1 11.1l1.3 1.3M12.4 3.6l-1.3 1.3M4.9 11.1l-1.3 1.3" strokeLinecap="round" /></svg>
              </span>
              <span className="panelTitle wide">设置</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  )
}
