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
import { Menu, Modal } from './ui-primitives/index.ts'
import {
  directoryPickerCreateDirectory, directoryPickerList,
} from '../api/directory-picker.ts'
import {
  workspaceCreate,
  workspaceDelete as deleteWorkspaceCall,
  workspaceRename as renameWorkspaceCall,
  type WorkspaceStreams,
} from '../api/workspace.ts'
import { DirectoryBrowser } from './DirectoryBrowser.tsx'
import { BrandMark } from './BrandMark.tsx'
import type { RowActions } from './session-actions/rows.tsx'
import type { RowMembership } from '../api/session-row-menu.tsx'
import { useAppState } from '../state/hooks.ts'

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
  /** Opens the right dock's terminal page for the selected session (the
   * restored sidebar terminal entry; the dock owns the actual terminal). */
  readonly onOpenTerminal?: () => void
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
  /** The workspace follow stream (baseline + increments); absent falls back
   * to one baseline read. */
  readonly workspaceStreams?: WorkspaceStreams
  /** Whether the connection is live (the follow stream reopens on flip). */
  readonly workspaceConnected?: boolean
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
  const reading = useAppState().reading.items
  const rpc = useMemo(() => createWebConnectionRpc(), [])
  const { baseline, refresh: refreshBaseline } = useWorkspaceBaseline(
    rpc,
    props.workspaceStreams,
    props.workspaceConnected,
  )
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
  // The workspace row menu's rename/delete dialogs (dsh WorkspaceBrowser).
  const [workspaceRename, setWorkspaceRename] = useState<{ readonly id: string, readonly title: string } | null>(null)
  const [workspaceDelete, setWorkspaceDelete] = useState<{ readonly id: string, readonly title: string } | null>(null)
  const [workspaceTitleDraft, setWorkspaceTitleDraft] = useState('')
  const [workspaceDialogBusy, setWorkspaceDialogBusy] = useState(false)
  // A subagent child never becomes a sidebar row (the dsh `sessionVisible`):
  // the backend lists children so their parent titles resolve and so a child
  // can be addressed, and the catalogue's dropdown is the only way in.
  const ordinaryRows = props.rows.filter((row) => row.origin !== 'subagent')
  const visibleIds = new Set(ordinaryRows.map((row) => row.sessionId))
  // The tree face renders whenever the workspace baseline carries at
  // least one workspace and the group-by mode keeps grouping (WEB-03:
  // the dsh `groupByWorkspace` pushes every caller-ordered workspace
  // group — an empty group renders its header, and sessions outside
  // every workspace trail in the Ungrouped arm below). A zero-workspace
  // baseline keeps the flat fallback (the roster judgment: a baseline
  // with no workspaces must not suppress the list — and a tree with no
  // treeitem must not claim role=tree). The flat arm carries the rows
  // when the baseline is unavailable (capability absence) or the user
  // picked 单列表.
  const treeGrouped = baseline !== undefined
    && baseline.items.length > 0
    && groupBy !== 'flat'
  const searching = searchQuery.trim() !== ''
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
  const submitWorkspaceRename = (): void => {
    if (workspaceRename === null || workspaceDialogBusy) return
    const title = workspaceTitleDraft.trim()
    if (title === '') return
    setWorkspaceDialogBusy(true)
    setPickerError(null)
    void renameWorkspaceCall(rpc, workspaceRename.id, title)
      .then(async () => {
        await refreshBaseline()
        setWorkspaceRename(null)
      })
      .catch((reason: unknown) => {
        setPickerError(reason instanceof Error ? reason.message : String(reason))
      })
      .finally(() => { setWorkspaceDialogBusy(false) })
  }
  const confirmWorkspaceDelete = (): void => {
    if (workspaceDelete === null || workspaceDialogBusy) return
    setWorkspaceDialogBusy(true)
    setPickerError(null)
    void deleteWorkspaceCall(rpc, workspaceDelete.id)
      .then(async () => {
        await refreshBaseline()
        setWorkspaceDelete(null)
      })
      .catch((reason: unknown) => {
        setPickerError(reason instanceof Error ? reason.message : String(reason))
      })
      .finally(() => { setWorkspaceDialogBusy(false) })
  }
  return (
    <div className="sidebarCol">
      <div className={railRootClass} id="sidebarRoot">
        <div className="logoRow" id="logoRow">
          {wide && (
            <button type="button" className="brand brandWide" id="brandNewSession" aria-label="新会话" onClick={() => { props.onNewSession() }}>
            <span className="brandIdentity" aria-hidden="true">
              <span className="brandMark">
                <BrandMark size={24} />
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
                <BrandMark size={24} />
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
          <button
            type="button"
            className="panelRow"
            data-panel="terminal"
            onClick={() => props.onOpenTerminal?.()}
          >
            <span className="panelGlyph" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="m3 4.5 3.5 3.5L3 11.5M8.5 11.5h4.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
            </span>
            {wide && <span className="panelTitle wide">终端</span>}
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
                  accountedSessionIds={searching ? undefined : accountedIds}
                  flatHeading={searching || groupBy === 'flat' ? undefined : '未分组'}
                  archivedSessionIds={baseline?.archivedSessionIds ?? []}
                  orderBy={orderBy}
                  archivedFilter={archivedFilter}
                  reading={reading}
                  rowMenu={props.rowMenu === undefined
                    ? undefined
                    : (row) => props.rowMenu?.(row, membershipOf(row))}
                  workspaceGroups={
                    baseline === undefined || !treeGrouped || searching ? undefined : (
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
                          blank: row.blank,
                        }))}
                        searchQuery={searchQuery}
                        orderBy={orderBy}
                        archivedFilter={archivedFilter}
                        reading={reading}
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
                        onRenameWorkspace={(id, title) => {
                          setWorkspaceRename({ id, title })
                          setWorkspaceTitleDraft(title)
                        }}
                        onDeleteWorkspace={(id, title) => { setWorkspaceDelete({ id, title }) }}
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
      <Modal
        open={workspaceRename !== null}
        onClose={() => { if (!workspaceDialogBusy) setWorkspaceRename(null) }}
        title="重命名工作区"
        closeLabel="关闭"
        footer={(
          <>
            <button type="button" className="button buttonOutline" disabled={workspaceDialogBusy} onClick={() => { setWorkspaceRename(null) }}>取消</button>
            <button type="button" className="button" disabled={workspaceDialogBusy || workspaceTitleDraft.trim() === ''} onClick={submitWorkspaceRename}>重命名</button>
          </>
        )}
      >
        <input
          className="workspaceDialogInput"
          aria-label="工作区名称"
          value={workspaceTitleDraft}
          onChange={(event) => { setWorkspaceTitleDraft(event.currentTarget.value) }}
          onKeyDown={(event) => { if (event.key === 'Enter') submitWorkspaceRename() }}
        />
      </Modal>
      <Modal
        open={workspaceDelete !== null}
        onClose={() => { if (!workspaceDialogBusy) setWorkspaceDelete(null) }}
        title="删除工作区"
        closeLabel="关闭"
        footer={(
          <>
            <button type="button" className="button buttonOutline" disabled={workspaceDialogBusy} onClick={() => { setWorkspaceDelete(null) }}>取消</button>
            <button type="button" className="button buttonDanger" disabled={workspaceDialogBusy} onClick={confirmWorkspaceDelete}>删除</button>
          </>
        )}
      >
        <p>删除工作区“{workspaceDelete?.title ?? ''}”后，其会话将进入“未分组”。</p>
      </Modal>
    </div>
  )
}
