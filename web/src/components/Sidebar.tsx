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
import type { ShortcutCatalogEntry } from './shortcuts/types.ts'
import { SessionList } from './SessionList.tsx'
import { WorkspaceGroups, useWorkspaceBaseline } from './WorkspaceGroups.tsx'
import { createWebConnectionRpc } from '../api/index.ts'
import { AccountMenu } from './account/AccountMenu.tsx'
import { Menu } from './ui-primitives/index.ts'
import {
  directoryPickerCreateDirectory, directoryPickerList,
} from '../api/directory-picker.ts'
import { workspaceCreate } from '../api/workspace.ts'
import { DirectoryBrowser } from './DirectoryBrowser.tsx'
import type { RowActions } from './session-actions/rows.tsx'
import type { RowMembership } from '../api/session-row-menu.tsx'

/** The session-grouping mode (the dsh `SessionGroupBy`). */
export type SessionGroupBy = 'workspace' | 'workspace-tree' | 'flat'
/** The session-ordering mode (the dsh `SessionOrderBy`). */
export type SessionOrderBy = 'manual' | 'updated'
/** The archived-row filter (the dsh `ArchivedFilter`). */
export type ArchivedFilter = 'default' | 'show' | 'only'

declare global {
  /** The build's stamped client version (A1; empty when unstamped). */
  const __FR_CLIENT_VERSION__: string
  /** The build's stamped commit hash (A1; empty when unstamped). */
  const __FR_CLIENT_COMMIT_HASH__: string
  /** Whether the build's worktree was dirty (A1; `'true'`/`'false'`). */
  const __FR_CLIENT_GIT_DIRTY__: string
}

/** The center-column faces the sidebar can select (the dsh top panel list:
 * Plugins and Automation tasks open as main panels; the conversation is the
 * default face). Settings is NOT a panel — it is the `More` account menu's
 * floating overlay (LEDGER C1/A9); the terminal lives in the right dock
 * (Phase 5), not in the sidebar. */
export type SidebarPanel = 'chat' | 'plugins' | 'automation'

/** The sidebar view-options copy (the dsh `ui-workspace` locale subset). */
export const viewOptionsZh = {
  label: '视图选项',
  groupByLabel: '分组方式',
  groupByWorkspace: '按工作区',
  groupByWorkspaceTree: '按工作区树',
  groupByFlat: '单列表',
  orderByLabel: '排序方式',
  orderByManual: '手动排序',
  orderByUpdated: '最近更新',
  filterByLabel: '筛选会话',
  hideArchived: '隐藏已归档',
  showArchived: '全部对话（显示已归档）',
  onlyArchived: '仅显示已归档',
  addWorkspace: '新建工作区',
} as const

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
  /** Effective new-session keys; absent means Linux's fixed legacy chord. */
  readonly newSessionShortcut?: ShortcutCatalogEntry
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

/** The local-build version chip (A1, the dsh `localBuildVersion`): a
 * `version-commit[-dirty]` string, or undefined when the build stamped no
 * version (the shipped default), so the badge stays absent. */
export function localBuildVersion(): string | undefined {
  const version = typeof __FR_CLIENT_VERSION__ === 'string' ? __FR_CLIENT_VERSION__ : ''
  if (version === '') return undefined
  const commit = typeof __FR_CLIENT_COMMIT_HASH__ === 'string' ? __FR_CLIENT_COMMIT_HASH__ : ''
  return version
    + (commit === '' ? '' : `-${commit}`)
    + (__FR_CLIENT_GIT_DIRTY__ === 'true' ? '-dirty' : '')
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
  const { baseline, refresh: refreshBaseline } = useWorkspaceBaseline(rpc)
  // The workspace search capsule (D30): collapsed to the lens button by
  // default; expanding mounts the input (the dsh `_5XhDoq_searchSlot`
  // geometry). The query filters the session rows through `onSearch`
  // (SessionList's filter); collapsing clears it.
  const [searchOpen, setSearchOpen] = useState(false)
  const [searchOnExpand, setSearchOnExpand] = useState(false)
  const searchRoot = useRef<HTMLDivElement | null>(null)
  const searchInput = useRef<HTMLInputElement | null>(null)
  const [searchQuery, setSearchQuery] = useState('')
  // The view-options face (A5, the dsh `WorkspaceBrowser` header): the
  // client-side presentation state the view-options menu drives.
  const [groupBy, setGroupBy] = useState<SessionGroupBy>('workspace')
  const [orderBy, setOrderBy] = useState<SessionOrderBy>('manual')
  const [archivedFilter, setArchivedFilter] = useState<ArchivedFilter>('default')
  const [viewMenuOpen, setViewMenuOpen] = useState(false)
  // The new-workspace directory browser (A5): a one-shot dialog that creates a
  // workspace over the picked directory.
  const [pickerOpen, setPickerOpen] = useState(false)
  const [pickerBusy, setPickerBusy] = useState(false)
  const [pickerError, setPickerError] = useState<string | null>(null)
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
  // The group-by mode (A5 view options) decides whether the tree face renders
  // at all: `flat` collapses grouping to the single list.
  const treeGrouped = treeAccountsRows && groupBy !== 'flat'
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
  useEffect(() => {
    if (!wide || !searchOnExpand) return
    const timer = window.setTimeout(() => {
      searchInput.current?.focus({ preventScroll: true })
      setSearchOnExpand(false)
    }, 150)
    return () => { window.clearTimeout(timer) }
  }, [wide, searchOnExpand])
  useEffect(() => {
    if (!wide || !searchOpen || searchOnExpand) return
    const onClick = (event: MouseEvent): void => {
      if (!(event.target instanceof Node) || searchRoot.current?.contains(event.target) === true) return
      searchInput.current?.blur()
      if (searchQuery.trim() === '') setSearchOpen(false)
    }
    document.addEventListener('click', onClick)
    return () => { document.removeEventListener('click', onClick) }
  }, [wide, searchOpen, searchOnExpand, searchQuery])
  const railRootClass = railRootClassName(props.collapsed, settled, everWide.current)
  const buildVersion = localBuildVersion()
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
              <span className="brandName">Fly Rafter{buildVersion === undefined ? null : <span className="buildVersion">{buildVersion}</span>}</span>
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
          {wide && props.newSessionShortcut?.keys.length !== 0 && (
            <span className="newSessionShortcut" aria-hidden={(props.newSessionShortcut !== undefined) ? 'true' : undefined}>
              {(props.newSessionShortcut?.keys ?? ['⌘', 'N']).map(key => <kbd className="keyCap" key={key}>{key}</kbd>)}
            </span>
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
              <div className={`sectionActions${searchOpen ? ' sectionActionsHidden' : ''}`}>
                <Menu
                  open={viewMenuOpen}
                  onClose={() => { setViewMenuOpen(false) }}
                  align="end"
                  dense
                  portal
                  selectedIds={[
                    groupBy,
                    orderBy,
                    { default: 'hide-archived', show: 'show-archived', only: 'only-archived' }[archivedFilter],
                  ]}
                  items={[
                    { type: 'label', id: 'group-by', text: viewOptionsZh.groupByLabel },
                    { id: 'workspace', label: viewOptionsZh.groupByWorkspace },
                    { id: 'workspace-tree', label: viewOptionsZh.groupByWorkspaceTree },
                    { id: 'flat', label: viewOptionsZh.groupByFlat },
                    { type: 'separator', id: 'order-by-separator' },
                    { type: 'label', id: 'order-by', text: viewOptionsZh.orderByLabel },
                    { id: 'manual', label: viewOptionsZh.orderByManual },
                    { id: 'updated', label: viewOptionsZh.orderByUpdated },
                    { type: 'separator', id: 'archived-filter-separator' },
                    { type: 'label', id: 'filter-by', text: viewOptionsZh.filterByLabel },
                    { id: 'hide-archived', label: viewOptionsZh.hideArchived },
                    { id: 'show-archived', label: viewOptionsZh.showArchived },
                    { id: 'only-archived', label: viewOptionsZh.onlyArchived },
                  ]}
                  onSelect={(id) => {
                    if (id === 'workspace' || id === 'workspace-tree' || id === 'flat') setGroupBy(id)
                    else if (id === 'manual' || id === 'updated') setOrderBy(id)
                    else if (id === 'hide-archived') setArchivedFilter('default')
                    else if (id === 'show-archived') setArchivedFilter('show')
                    else if (id === 'only-archived') setArchivedFilter('only')
                    setViewMenuOpen(false)
                  }}
                  anchor={(
                    <button
                      type="button"
                      className="iconButton"
                      aria-label={viewOptionsZh.label}
                      title={viewOptionsZh.label}
                      aria-haspopup="menu"
                      aria-expanded={viewMenuOpen}
                      onClick={() => { setViewMenuOpen((value) => !value) }}
                    >
                      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5h11M4.5 8h7M6.5 11.5h3" strokeLinecap="round" /></svg>
                    </button>
                  )}
                />
                <button
                  type="button"
                  className="iconButton"
                  aria-label={viewOptionsZh.addWorkspace}
                  title={viewOptionsZh.addWorkspace}
                  onClick={() => { setPickerError(null); setPickerOpen(true) }}
                >
                  <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" strokeLinejoin="round" /><path d="M8 7.3v3.4M6.3 9h3.4" strokeLinecap="round" /></svg>
                </button>
              </div>
              <div className={`searchSlot${searchOpen ? ' searchSlotExpanded' : ''}`}>
                <div className={`search${searchOpen ? ' searchExpanded' : ''}`} ref={searchRoot}>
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
                          ref={searchInput}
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
                  onClick={() => { setSearchOpen(true); setSearchOnExpand(true); props.onToggleCollapsed() }}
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
                    baseline === undefined || !treeGrouped ? undefined : (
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
                        orderBy={orderBy}
                        archivedFilter={archivedFilter}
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
      {pickerError === null ? null : <div className="sidebarPickerError" role="alert">{pickerError}</div>}
      <DirectoryBrowser
        open={pickerOpen}
        busy={pickerBusy}
        listDirectory={(path, signal) => directoryPickerList(rpc, path, signal)}
        createDirectory={(path, name) => directoryPickerCreateDirectory(rpc, path, name)}
        onClose={() => { if (!pickerBusy) setPickerOpen(false) }}
        onOpen={(path) => {
          setPickerBusy(true)
          setPickerError(null)
          void (async () => {
            try {
              await workspaceCreate(rpc, path)
              setPickerBusy(false)
              setPickerOpen(false)
              await refreshBaseline()
            } catch (reason) {
              setPickerBusy(false)
              setPickerError(reason instanceof Error ? reason.message : String(reason))
            }
          })()
        }}
      />
    </div>
  )
}
