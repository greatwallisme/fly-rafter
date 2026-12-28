/** The right dock (LEDGER I: the dsh `ui-sidebar-right` column).
 *
 * The chrome is the ported docking kit's `DockLayout` over a `DockController`
 * (the verbatim `web/src/components/dockkit`), seeded with a start-page tab and
 * capped at two panes the way dsh caps its right bar. Each tab is one page type
 * dispatched by its opaque `kind`: the guide (start), the workspace file tree,
 * a terminal, a document preview, and a sandboxed browser. The header's corner
 * control opens and collapses the whole column; inside, the kit's own
 * split/fullscreen/close controls drive the layout.
 */

import { useEffect, useMemo, useRef, useSyncExternalStore } from 'react'
import type { JSX, ReactNode } from 'react'
import { DockLayout } from '../dockkit/components/DockSurface.tsx'
import type { DockLabels } from '../dockkit/contract/adapter.ts'
import type { PaneId, TabId, TabRecord } from '../dockkit/contract/types.ts'
import { DockController } from '../dockkit/engine/controller.ts'
import { canSplit } from '../dockkit/engine/constraints.ts'
import { dockPaneIds, findTabPane, getPane, getTab } from '../dockkit/engine/tree.ts'
import type { TabFactory } from '../dockkit/engine/initial.ts'
import { Tooltip } from '../ui-primitives/Tooltip.tsx'
import { IconPanelLeftOutlineRegular } from '../ui-primitives/icons/index.tsx'
import { TerminalPage } from '../TerminalPage.tsx'
import type { TerminalStreams } from '../../api/terminal.ts'
import type { RpcCaller } from '../../transport/rpc.ts'
import type { WebClient } from '../../api/connection.ts'
import { GuideBody } from './guide-body.tsx'
import { FilesBody } from './files-body.tsx'
import { DocumentBody, newPdfStoreInstance } from './document-body.tsx'
import { TabLifetime } from '../documentpreview/tab-lifetime.ts'
import { PlanPreview, type PlanPreviewDocument } from '../plan/PlanPreview.tsx'
import { BrowserBody } from './browser-body.tsx'
import { dockZh, pageTitles } from './dock-labels.ts'
import { SubagentSidebarChat } from '../SubagentSidebarChat.tsx'
import { parseSubagentChatAddress } from '../subagent-chat-address.ts'
import { resolveWorkspacePath } from '../ui-primitives/dsh-deps.ts'
import { ReviewTab } from '../deliverables/ReviewTab.tsx'
import { CHANGES_REVIEW_KIND } from '../deliverables/review-definition.ts'
import { forgetReviewView, reviewViewStore } from '../deliverables/review-state.ts'
import { readSidebarLayout, writeSidebarLayout } from './persistence.ts'

/** The kind strings the dock dispatches on (opaque to the kit). */
export const GUIDE_KIND = 'guide'
export const FILES_KIND = 'files'
export const TERMINAL_KIND = 'terminal'
export const DOCUMENT_KIND = 'document'
export const BROWSER_KIND = 'browser'
/** The plan preview kind: contentId `plan:<callId>` opens a submitted plan. */
export const PLAN_KIND = 'plan'
export const SUBAGENT_CHAT_KIND = 'subagentchat'

/** The kit's label contract from the product dictionary. */
const DOCK_LABELS: DockLabels = {
  emptyPane: dockZh['dock.emptyPane'],
  splitPane: dockZh['dock.splitPane'],
  splitPaneDisabled: dockZh['dock.splitPaneDisabled'],
  splitPaneNarrow: dockZh['dock.splitPaneNarrow'],
  closeTab: dockZh['dock.closeTab'],
  addTab: dockZh['dock.addTab'],
  dockFloat: dockZh['dock.dockFloat'],
  closeFloat: dockZh['dock.closeFloat'],
  dropZone: {
    center: dockZh['dock.drop.center'],
    left: dockZh['dock.drop.left'],
    right: dockZh['dock.drop.right'],
    top: dockZh['dock.drop.top'],
    bottom: dockZh['dock.drop.bottom'],
  },
}

/** A tab factory seeding a start-page tab (the initial pane and every split). */
const guideTab: TabFactory = (id: TabId): TabRecord =>
  ({ id, kind: GUIDE_KIND, contentId: 'sidebar://guide', title: pageTitles.guide })

/** The basename of one path, for a document tab's title. */
function baseName(path: string): string {
  return path.split('/').filter((part) => part !== '').at(-1) ?? path
}

/** The content id an opener claims for a tab. The changes-review index rides
 * the query string as view state, not part of the address; every other kind
 * keeps its content id verbatim (the terminal's `?new=1` is the auto-create
 * gate, so stripping it would open an empty terminal page). */
export function openTabContentId(kind: string, contentId: string): string {
  return kind === CHANGES_REVIEW_KIND ? (contentId.split('?')[0] ?? contentId) : contentId
}

/** Whether the viewport is narrow enough that dsh opens the panel fullscreen. */
function viewportIsNarrow(): boolean {
  return typeof window !== 'undefined' && window.innerWidth < 768
}

/** Props for the right dock. */
export interface RightDockProps {
  readonly rpc: RpcCaller
  readonly streams: TerminalStreams | undefined
  readonly client: WebClient
  readonly sessionId: string | undefined
  /** The session's working directory; the file tree's root. */
  readonly cwd: string | undefined
  /** The application's own origin, blocked by the browser allowlist. */
  readonly applicationOrigin?: string
  readonly subagentRows?: readonly import('../../api/rpc.ts').SessionSummaryRow[]
  onActivate(ownerSessionId: string): void
  readonly onClose: () => void

  /** The current session's submitted plans, keyed by callId (the right dock's
   * `plan:*` document source). */
  readonly plans?: readonly PlanPreviewDocument[]
  /** A review-only plan document whose tab is `plan:review`. */
  readonly temporaryPlan?: PlanPreviewDocument | undefined
  /** A tab a caller asks the dock to claim on mount (the plan card opener). */
  readonly openTab?: { readonly kind: string; readonly contentId: string; readonly title: string; readonly initialIndex?: number } | undefined
  /** Notified once the requested tab has been claimed. */
  readonly onOpenTabConsumed?: () => void
}

/** The per-session surface itself, independent of React's off-screen
 * recreation. A document preview or terminal must never be replaced by a
 * freshly minted guide when its host is moved or re-mounted in the same page.
 */
const SESSION_CONTROLLERS = new Map<string, DockController>()

function controllerForSession(sessionId: string | undefined): DockController {
  if (sessionId === undefined) return new DockController({ makeInitialTab: guideTab, makePaneTab: guideTab })
  const existing = SESSION_CONTROLLERS.get(sessionId)
  if (existing !== undefined) return existing
  const created = new DockController({
    makeInitialTab: guideTab,
    makePaneTab: guideTab,
    initial: readSidebarLayout(sessionId),
  })
  SESSION_CONTROLLERS.set(sessionId, created)
  return created
}

/** The right-dock chrome + the docked surface. */
export function RightDock(props: RightDockProps): JSX.Element {
  const { rpc, streams, sessionId, cwd, applicationOrigin, onClose, plans, temporaryPlan, openTab, onOpenTabConsumed } = props

  // One surface per session: a session switch gets a fresh layout (dsh's
  // per-session store).
  const dock = controllerForSession(sessionId)
  // The live PDF view-state store (dsh's per-session PdfStore instance).
  const pdfStore = useMemo(() => newPdfStoreInstance(), [])
  const snapshot = useSyncExternalStore(dock.subscribe, dock.getSnapshot)
  const state = snapshot.state
  useEffect(() => {
    if (sessionId === undefined) return
    return dock.subscribe(() => {
      const latest = dock.getSnapshot().state
      const minted = [...Object.keys(latest.nodes), ...Object.keys(latest.tabs)]
        .map(id => Number(id.replace(/^[a-z]+/u, '')))
        .filter(Number.isFinite)
        .reduce((highest, id) => Math.max(highest, id), 0)
      writeSidebarLayout(sessionId, { layout: latest, minted })
    })
  }, [dock, sessionId])
  // Tab-record lifetimes: opened tabs get a signal; closed tabs release theirs
  // (the dsh occurrence signal contract reduced to fr's tab registry).
  const tabLifetimes = useRef(new Map<TabId, TabLifetime>())
  const seenTabIds = useRef(new Set<TabId>())
  for (const tabId of Object.keys(state.tabs) as TabId[]) {
    if (!seenTabIds.current.has(tabId)) {
      seenTabIds.current.add(tabId)
      tabLifetimes.current.set(tabId, new TabLifetime())
      if (state.tabs[tabId]?.kind === CHANGES_REVIEW_KIND) {
        const signal = tabLifetimes.current.get(tabId)?.signal
        signal?.addEventListener('abort', () => { forgetReviewView(`${sessionId ?? ''}:${tabId}`) }, { once: true })
      }
    }
  }
  const tabLifetime = (tabId: TabId): TabLifetime => {
    const existing = tabLifetimes.current.get(tabId)
    if (existing !== undefined) return existing
    const created = new TabLifetime()
    tabLifetimes.current.set(tabId, created)
    seenTabIds.current.add(tabId)
    return created
  }
  // A closed tab's lifetime ends (releases PDF page/zoom and any other
  // retained view state); undo of the close mints a fresh tab id.
  useEffect(() => {
    for (const [tabId, lifetime] of tabLifetimes.current) {
      if (!(tabId in state.tabs) && !lifetime.aborted) lifetime.close()
    }
  }, [state.tabs])

  // The column is open while this component is mounted; mark it expanded so the
  // kit draws its docked tree (the closed state is App not rendering us).
  useEffect(() => { if (!state.expanded) dock.setExpanded(true) }, [dock, state.expanded])

  const autoFullscreen = viewportIsNarrow()
  const fullscreen = autoFullscreen || state.mode === 'fullscreen'
  const toggleFullscreen = (): void => {
    if (autoFullscreen) { onClose(); return }
    dock.setMode(state.mode === 'fullscreen' ? 'push' : 'fullscreen')
  }

  const openPage = (kind: string, contentId: string, title: string): void => {
    dock.openContent({ kind, contentId, title })
  }

  // The add control seeds a start page; hide it in a pane that already shows one.
  const canAddTab = (paneId: PaneId): boolean =>
    !getPane(state, paneId).tabs.some((tabId) => getTab(state, tabId).kind === GUIDE_KIND)

  // A lone docked guide is the column's home page, not a page to close: dsh
  // withholds its close route (`canCloseTab` false when the guide is the only
  // docked tab, SidebarRight stores.ts), which the kit renders as a quiet chip
  // with no capsule and no close control. Passing nothing left every tab
  // closable, so the start page drew a grey capsule and an X (D44).
  const canCloseTab = (tabId: TabId): boolean => {
    const tab = getTab(state, tabId)
    if (tab.kind !== GUIDE_KIND) return true
    const pane = findTabPane(state, tabId)
    return !(pane.host === 'dock' && pane.tabs.length === 1 && dockPaneIds(state).length === 1)
  }

  const planDocuments = plans ?? []
  const planOf = (contentId: string): PlanPreviewDocument | undefined => {
    if (contentId === 'plan:review') return temporaryPlan
    const callId = contentId.replace(/^plan:/, '')
    return planDocuments.find((plan) => plan.callId === callId)
  }
  // The opener: claim a caller-requested tab once on mount, then report it.
  useEffect(() => {
    if (openTab === undefined) return
    const rawIndex = openTab.initialIndex ?? Number(new URLSearchParams(openTab.contentId.split('?')[1] ?? '').get('index') ?? 0)
    const index = Number.isSafeInteger(rawIndex) && rawIndex >= 0 ? rawIndex : 0
    const contentId = openTabContentId(openTab.kind, openTab.contentId)
    const tabId = dock.openContent({ ...openTab, contentId })
    if (openTab.kind === CHANGES_REVIEW_KIND) {
      reviewViewStore(`${sessionId ?? ''}:${tabId}`, index).update({ index })
    }
    onOpenTabConsumed?.()
  }, [dock, openTab, onOpenTabConsumed, sessionId])
  const renderTab = (tab: TabRecord): ReactNode => {
    switch (tab.kind) {
      case GUIDE_KIND:
        return (
          <GuideBody
            onPick={(kind) => {
              if (kind === 'files') openPage(FILES_KIND, 'sidebar://files', pageTitles.files)
              else openPage(TERMINAL_KIND, 'sidebar://terminal?new=1', pageTitles.terminal)
              dock.closeTab(tab.id)
            }}
          />
        )
      case FILES_KIND:
        return sessionId === undefined || cwd === undefined
          ? <div className="rdStatusNote">请先选择会话。</div>
          : (
              <FilesBody
                rpc={rpc}
                sessionId={sessionId}
                root={cwd}
                onOpen={(path) => { openPage(DOCUMENT_KIND, `file:${path}`, baseName(path)) }}
              />
            )
      case TERMINAL_KIND:
        return (
          <TerminalPage
            rpc={rpc}
            streams={streams}
            sessionId={sessionId}
            autoCreate={tab.contentId === 'sidebar://terminal?new=1'}
          />
        )
      case DOCUMENT_KIND:
        return sessionId === undefined
          ? <div className="rdStatusNote">请先选择会话。</div>
          : <DocumentBody rpc={rpc} sessionId={sessionId} path={tab.contentId.replace(/^file:/, '')}
            tabId={tab.id} lifetime={tabLifetime(tab.id)} pdfStore={pdfStore} />
      case PLAN_KIND:
        return <PlanPreview document={planOf(tab.contentId)} />
      case SUBAGENT_CHAT_KIND: {
        const address = parseSubagentChatAddress(tab.contentId)
        const child = props.subagentRows?.find(row => row.sessionId === address?.childSessionId)
        return child === undefined ? <div className="rdStatusNote">正在读取子智能体会话…</div>
          : <SubagentSidebarChat client={props.client} rpc={rpc} row={child} parentSessionId={address?.parentSessionId ?? sessionId ?? ''} />
      }
      case CHANGES_REVIEW_KIND:
        return <ReviewTab contentId={tab.contentId} initialIndex={0} reviewKey={`${sessionId ?? ''}:${tab.id}`}
          onOpenFile={path => { openPage(DOCUMENT_KIND, `file:${resolveWorkspacePath(cwd, path)}`, baseName(path)) }} />
      case BROWSER_KIND:
        return <BrowserBody applicationOrigin={applicationOrigin} />
      default:
        return <div className="rdStatusNote">{dockZh['tab.unavailable']}</div>
    }
  }

  return (
    <div
      className={fullscreen ? 'rdRoot rdRootFullscreen' : 'rdRoot'}
      id="rightDock"
      data-testid="right-dock"
      data-dock-mode={fullscreen ? 'fullscreen' : 'push'}
    >
      <div className="rdSurface">
        <DockLayout
          state={state}
          canSplit={canSplit(state) && dockPaneIds(state).length < 2}
          dropZones="horizontal"
          minPaneFraction={0.2}
          canAddTab={canAddTab}
          canCloseTab={canCloseTab}
          intents={dock}
          labels={DOCK_LABELS}
          renderTab={renderTab}
          active
          chrome={(
            <>
              <Tooltip label={fullscreen ? dockZh['chrome.exitFullscreen'] : dockZh['chrome.toFullscreen']} side="bottom" delayMs={500}>
                <button
                  type="button"
                  className="rdChromeBtn"
                  aria-label={fullscreen ? dockZh['chrome.exitFullscreen'] : dockZh['chrome.toFullscreen']}
                  data-right-dock-mode={fullscreen ? 'push' : 'fullscreen'}
                  onClick={toggleFullscreen}
                >
                  {fullscreen
                    ? <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="M6 2v4H2M10 14v-4h4" strokeLinecap="round" strokeLinejoin="round" /></svg>
                    : <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="M2 6V2h4M14 10v4h-4" strokeLinecap="round" strokeLinejoin="round" /></svg>}
                </button>
              </Tooltip>
              <Tooltip label={dockZh['chrome.collapse']} side="bottom" delayMs={500}>
                <button
                  type="button"
                  className="rdChromeBtn"
                  aria-label={dockZh['chrome.collapseAria']}
                  data-right-dock-toggle
                  onClick={onClose}
                >
                  <IconPanelLeftOutlineRegular size={16} className="rdCollapseGlyph" />
                </button>
              </Tooltip>
            </>
          )}
        />
      </div>
    </div>
  )
}
