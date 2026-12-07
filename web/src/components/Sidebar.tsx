/** The sidebar column (W1-e-3; the dsh `dom/22-typed.body.html`
 * `_71hQWq_root` sidebar transcribed: logo row, New Session, the global
 * panel list (Plugins / Automation tasks), the workspace region, and the
 * account foot.
 *
 * The session rows inside come from `SessionList`/`WorkspaceGroups` (the
 * dsh session tree). There is NO preset list here (D64): the dsh sidebar
 * never renders agent presets — the preset seat lives on the hero row
 * (`HeroShell`), so the roster rides that seat instead of a fabricated
 * sidebar group. An entry exists only once its view does (no invented
 * entries).
 */

import { useEffect, useMemo, useRef, useState, type JSX } from 'react'
import type { SessionSummaryRow } from '../api/rpc.ts'
import { SessionList } from './SessionList.tsx'
import { WorkspaceGroups, useWorkspaceBaseline } from './WorkspaceGroups.tsx'
import { createWebConnectionRpc } from '../api/index.ts'
import { AccountMenu } from './account/AccountMenu.tsx'
import type { RowActions } from './session-actions/rows.tsx'
import type { RowMembership } from '../api/session-row-menu.tsx'

/** The center-column faces the sidebar can select (the dsh top panel list:
 * Plugins and Automation tasks open as main panels; the conversation is the
 * default face). Settings is NOT a panel — it is the `More` account menu's
 * floating overlay (LEDGER C1/A9); the terminal lives in the right dock
 * (Phase 5), not in the sidebar. */
export type SidebarPanel = 'chat' | 'plugins' | 'automation'

/** The sidebar's presentation inputs. */
export interface SidebarProps {
  readonly rows: readonly SessionSummaryRow[]
  readonly selectedId: string | undefined
  readonly error: string | undefined
  readonly onSelect: (sessionId: string) => void
  /** The new-session trigger (the dsh New Session button; the preset
   * choice is the hero seat's, not this button's). */
  readonly onNewSession: () => void
  readonly onSearch: ((query: string) => void) | undefined
  /** The collapse-rail state (A10, the dsh `SidebarRoot` collapse): the
   * settled target width (`sbRoot.collapsed`); the frame track follows it. */
  readonly collapsed: boolean
  /** The rail toggle (the `#sidebarToggle` button). */
  readonly onToggleCollapsed: () => void
  /** The right-side face toggle (Plugins / Automation main panels; absent
   * keeps the chat-only nav). */
  readonly panel?: SidebarPanel
  readonly onPanel?: (panel: SidebarPanel) => void
  /** Opens the floating settings overlay (the `More` account menu's Settings
   * row; the overlay owns the open flag, this only raises the intent). */
  readonly onOpenSettings: () => void
  /** Opens the feedback surface (the `More` account menu's Feedback row). */
  readonly onOpenFeedback: () => void
  /** The row action callbacks (W6-c). Absent keeps the plain rows. */
  readonly rowActions?: RowActions
  /** The per-row menu renderer (built by the app from the baseline facts). */
  readonly rowMenu?: (row: SessionSummaryRow, membership: RowMembership) => JSX.Element
}

/** The sidebar root class list (the dsh `SidebarRoot` collapse states).
 *
 * `wide` is the dsh derivation: while collapsing, content stays wide until the
 * 150ms fade settles, so the rail layout (`.collapsed`) applies only at settle;
 * expanding flips wide immediately. `.fading` runs the wide-content fade-out
 * mid-collapse; `.railIn` crossfades the rail icons in on a live collapse (a
 * cold start into the collapsed state renders statically — `everWide` false). */
export function railRootClassName(collapsed: boolean, settled: boolean, everWide: boolean): string {
  const wide = !collapsed || !settled
  return [
    'sbRoot',
    wide ? '' : 'collapsed',
    collapsed && wide ? 'fading' : '',
    !wide && everWide ? 'railIn' : '',
  ].filter((name) => name !== '').join(' ')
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
  // The workspace search capsule (D30): collapsed to the lens button by
  // default; expanding mounts the input (the dsh `_5XhDoq_searchSlot`
  // geometry). The query filters the session rows through `onSearch`
  // (SessionList's filter); collapsing clears it.
  const [searchOpen, setSearchOpen] = useState(false)
  const [searchQuery, setSearchQuery] = useState('')
  // A subagent child never becomes a sidebar row (the dsh `sessionVisible`):
  // the backend lists children so their parent titles resolve and so a child
  // can be addressed, and the catalogue's dropdown is the only way in.
  const ordinaryRows = props.rows.filter((row) => row.origin !== 'subagent')
  const visibleIds = new Set(ordinaryRows.map((row) => row.sessionId))
  // The tree face renders only when the baseline actually accounts visible
  // rows; otherwise the flat fallback carries them (a runtime-created session
  // in an unaccounted directory has no workspace row to hang under, and a
  // baseline with zero workspaces must not suppress the list — the defect the
  // roster e2e caught).
  const treeAccountsRows = baseline !== undefined
    && baseline.items.some((item) => item.sessionIds.some((sessionId) => visibleIds.has(sessionId)))
  // The ids the tree face accounts (visible rows only). The flat list renders
  // the complement (the dsh Ungrouped arm) so a session created after the
  // baseline snapshot — or one in an unaccounted directory — still gets a row.
  const treeGrouped = treeAccountsRows
  const accountedIds = treeGrouped && baseline !== undefined
    ? new Set(baseline.items.flatMap((item) => item.sessionIds).filter((id) => visibleIds.has(id)))
    : undefined
  const membershipOf = (row: SessionSummaryRow): { pinned: boolean, archived: boolean } => ({
    pinned: baseline?.pinnedSessionIds.includes(row.sessionId) ?? false,
    archived: baseline?.archivedSessionIds.includes(row.sessionId) ?? false,
  })
  // The collapse rail (A10, the dsh `SidebarRoot` slide+crossfade). `settled`
  // is true once the 150ms fade has finished (the rail layout then applies);
  // `everWide` gates the rail-in animation so a cold start into the collapsed
  // state renders the rail statically.
  const [settled, setSettled] = useState(props.collapsed)
  useEffect(() => {
    if (!props.collapsed) {
      setSettled(false)
      return
    }
    const timer = window.setTimeout(() => { setSettled(true) }, 150)
    return () => { window.clearTimeout(timer) }
  }, [props.collapsed])
  const everWide = useRef(!props.collapsed)
  if (!props.collapsed) everWide.current = true
  // The dsh `wide` derivation: while collapsing, content stays wide until the
  // fade settles, so the rail layout (and wide-only unmount) applies only at
  // settle; expanding flips wide immediately.
  const wide = !props.collapsed || !settled
  const railRootClass = railRootClassName(props.collapsed, settled, everWide.current)
  return (
    <div className="sidebarCol">
      <div className={railRootClass} id="sidebarRoot">
        <div className="logoRow" id="logoRow">
          {wide && (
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
          )}
          <button
            type="button"
            className="iconButton toggle"
            id="sidebarToggle"
            aria-label={props.collapsed ? '展开侧边栏' : '收起侧边栏'}
            aria-expanded={!props.collapsed}
            onClick={() => { props.onToggleCollapsed() }}
          >
            {!wide && (
              <span className="railMark" aria-hidden="true">
                <svg width="24" height="24" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path d="M22.4 0.57c-0.26-0.09-0.33 0.15-0.46 0.28-0.05 0.05-0.09 0.1-0.12 0.15-0.31 0.42-0.7 0.72-1.24 0.77-0.76 0.1-1.37 0.48-1.88 1.19-0.18-0.73-0.6-1.12-1.2-1.33-0.31-0.12-0.63-0.25-0.85-0.56-0.16-0.23-0.2-0.48-0.28-0.74-0.05-0.15-0.1-0.31-0.26-0.33-0.18-0.03-0.25 0.13-0.32 0.27-0.28 0.55-0.4 1.16-0.39 1.78 0.03 1.38 0.61 2.48 1.78 3.23 0.14 0.08 0.17 0.17 0.13 0.3-0.07 0.28-0.16 0.56-0.25 0.83-0.05 0.18-0.13 0.22-0.32 0.15-0.65-0.26-1.2-0.65-1.69-1.12-0.83-0.8-1.57-1.68-2.51-2.37-0.22-0.16-0.44-0.31-0.66-0.46-0.95-0.92 0.12-1.68 0.37-1.77 0.26-0.09 0.09-0.42-.75-0.41-0.84 0-1.61 0.29-2.59 0.66-0.15 0.06-0.3 0.1-0.45 0.13-0.89-0.17-1.82-0.2-2.78-0.1-1.82 0.21-3.27 1.06-4.34 2.53C-0.22 5.41-0.52 7.42-0.15 9.51c0.39 2.2 1.51 4.03 3.24 5.45 1.79 1.48 3.86 2.21 6.21 2.07 1.43-0.08 3.02-0.27 4.82-1.79 0.45 0.23 0.93 0.31 1.72 0.38 0.61 0.06 1.19-0.03 1.65-0.12 0.7-0.15 0.66-0.81 0.4-0.93-2.08-0.97-1.62-0.58-2.03-0.9 1.05-1.25 2.67-3.47 3.21-6.58 0.06-0.39 0.12-0.92 0.11-1.23-0.01-0.19 0.03-0.26 0.22-0.31 0.52-0.14 1.01-0.38 1.45-0.75 1.24-0.98 1.63-2.25 1.58-3.71-0.01-0.22-0.06-0.44-0.31-0.53ZM11.18 14.45c-2.02-1.72-3-2.36-3.4-2.38-0.38-0.02-0.31 0.44-0.23 0.74 0.09 0.3 0.2 0.51 0.36 0.77 0.11 0.18 0.19 0.43-0.11 0.58-0.65 0.33-1.78-0.35-1.83-0.39-1.32-0.92-2.41-2-3.18-3.4-0.75-1.34-1.19-2.79-1.26-4.32-0.02-0.38 0.09-0.51 0.46-0.58 0.49-0.09 0.99-0.11 1.48-0.04 2.05 0.3 3.81 1.24 5.27 2.89 0.84 0.97 1.47 2.1 2.13 3.17 0.69 1.1 1.44 2.11 2.39 2.92 0.34 0.3 0.6 0.52 0.86 0.67-0.77 0.09-2.06 0.1-2.94-0.44l0 0.01Z" />
                </svg>
              </span>
            )}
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
          {wide && (
            <span className="newSessionShortcut" aria-hidden="true"><kbd className="keyCap">⌘</kbd><kbd className="keyCap">N</kbd></span>
          )}
        </button>

        <nav className="panelList" aria-label="全局面板">
          <button
            type="button"
            className={`panelRow${props.panel === 'plugins' ? ' panelActive' : ''}`}
            data-panel="plugins"
            aria-current={props.panel === 'plugins' ? 'page' : undefined}
            onClick={() => props.onPanel?.('plugins')}
          >
            <span className="panelGlyph" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M8 2.2 3.3 4.9v6.2L8 13.8l4.7-2.7V4.9L8 2.2Z" strokeLinejoin="round" /><path d="M8 8.2v5.4M3.5 5l4.5 2.6L12.5 5" strokeLinejoin="round" /></svg>
            </span>
            {wide && <span className="panelTitle wide">插件</span>}
          </button>
          <button
            type="button"
            className={`panelRow${props.panel === 'automation' ? ' panelActive' : ''}`}
            data-panel="automation"
            aria-current={props.panel === 'automation' ? 'page' : undefined}
            onClick={() => props.onPanel?.('automation')}
          >
            <span className="panelGlyph" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="8" cy="8" r="5.8" /><path d="M8 5v3.2l2.2 1.4" strokeLinecap="round" strokeLinejoin="round" /></svg>
            </span>
            {wide && <span className="panelTitle wide">自动化任务</span>}
          </button>
        </nav>

        <div className="regionArea">
          <div className={`wbRoot${!wide ? ' rail' : ''}`} id="wbRoot">
            {wide && (
            <div className="sectionHeader">
              <span className={searchOpen ? 'sectionLabel sectionLabelHidden' : 'sectionLabel'}>工作区</span>
              <div className={`searchSlot${searchOpen ? ' searchSlotExpanded' : ''}`}>
                <div className={`search${searchOpen ? ' searchExpanded' : ''}`}>
                  <button
                    type="button"
                    className="searchButton"
                    aria-label="搜索会话"
                    aria-expanded={searchOpen}
                    onClick={() => {
                      // Collapsing clears the query with the capsule: the
                      // tree's filter reads this state, so leaving it set
                      // would keep an invisible filter applied.
                      if (searchOpen) {
                        setSearchQuery('')
                        props.onSearch?.('')
                      }
                      setSearchOpen((value) => !value)
                    }}
                  >
                    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="7" cy="7" r="4.6" /><path d="m10.5 10.5 3 3" strokeLinecap="round" /></svg>
                  </button>
                  {searchOpen
                    ? (
                        <input
                          className="searchInput"
                          type="text"
                          placeholder="搜索会话名称"
                          maxLength={500}
                          autoFocus
                          value={searchQuery}
                          onChange={(event) => {
                            setSearchQuery(event.target.value)
                            props.onSearch?.(event.target.value)
                          }}
                        />
                      )
                    : null}
                </div>
              </div>
            </div>
            )}
            {!wide && (
              <div className="search railSearch">
                <button
                  type="button"
                  className="searchButton"
                  aria-label="搜索会话"
                  onClick={() => { props.onToggleCollapsed() }}
                >
                  <svg width="18" height="18" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="7" cy="7" r="4.6" /><path d="m10.5 10.5 3 3" strokeLinecap="round" /></svg>
                </button>
              </div>
            )}
            <div className="listArea">
              {wide && (
              <div className="treeBody">
                <SessionList
                  rows={ordinaryRows}
                  selectedId={props.selectedId}
                  error={props.error}
                  onSelect={props.onSelect}
                  searchQuery={searchQuery}
                  accountedSessionIds={accountedIds}
                  unaccountedLabel={treeAccountsRows ? '未分组' : undefined}
                  rowMenu={props.rowMenu === undefined
                    ? undefined
                    : (row) => props.rowMenu?.(row, membershipOf(row))}
                  workspaceGroups={
                    baseline === undefined || !treeAccountsRows ? undefined : (
                      <WorkspaceGroups
                        baseline={baseline}
                        selectedId={props.selectedId}
                        onSelect={props.onSelect}
                        visibleSessionIds={visibleIds}
                        rows={ordinaryRows.map((row) => ({
                          sessionId: row.sessionId,
                          title: row.title,
                          cwd: row.cwd,
                          updatedAt: row.updatedAt,
                          running: row.running,
                        }))}
                        searchQuery={searchQuery}
                        rowMenu={props.rowMenu === undefined
                          ? undefined
                          : (row) => props.rowMenu?.(
                            // WorkspaceGroupsRow is a structural subset of the
                            // session summary the flat row menu renders (same
                            // id/title/cwd/updatedAt), so the menu's display
                            // title chain stays identical on both faces.
                            row as unknown as SessionSummaryRow,
                            membershipOf(row as unknown as SessionSummaryRow),
                          )}
                      />
                    )
                  }
                />
                <div className="fade" aria-hidden="true" />
              </div>
              )}
            </div>
          </div>
        </div>

        <div className="footArea">
          <div className="footerActions" />
          <div className="settingsArea">
            <AccountMenu
              onSettings={props.onOpenSettings}
              onFeedback={props.onOpenFeedback}
            />
          </div>
        </div>
      </div>
    </div>
  )
}
