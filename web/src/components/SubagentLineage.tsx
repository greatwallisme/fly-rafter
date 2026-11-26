/** The session-header lineage face (W5-e-2; the dsh
 * `ui-subagent::SubagentHeaderLineage` role).
 *
 * Two trigger variants over the same catalogue tree:
 *
 * - `switcher` — a child session's breadcrumb title becomes a dropdown over
 *   the parent's catalogue with the child highlighted (the dsh
 *   `conversation.session.header.lineage` slot);
 * - `count` — a root session's header actions band carries the descendant
 *   count and its dropdown (the dsh `conversation.session.header.actions`
 *   slot at order 10).
 *
 * dsh's recursion renders one level per explicitly expanded branch and asks
 * the host for that branch's own catalogue; this build has one projection per
 * session, so the tree renders the catalogue rows of every session the
 * manager already holds and expands a row by selecting it. A branch without a
 * loaded catalogue renders `loading`, never a fabricated leaf — the dsh
 * `isKnownLeaf` rule (a leaf is known only after its own catalogue reads
 * empty).
 *
 * Geometry: `web/src/styles/subagent.css` (value-for-value from the dsh
 * `SubagentHeaderLineage.module.css`).
 */

import { useCallback, useEffect, useMemo, useRef, useState, type JSX } from 'react'
import { createPortal } from 'react-dom'
import { catalogueOf, joinActivity, rowLabel, type SubagentCatalogEntry, type SubagentRow } from '../api/subagents.ts'
import { useProjection } from '../state/hooks.ts'
import { projectionStores } from '../state/projections.ts'
import { displayTitleOf } from './presentation.ts'
import type { SessionSummaryRow } from '../api/rpc.ts'

/** One catalogue snapshot per session, as the manager sees it. */
interface CatalogSnapshot {
  readonly state: 'loading' | 'ready'
  readonly entries: readonly SubagentRow[]
}

/** The lineage face's inputs. */
export interface SubagentLineageProps {
  /** The addressed session (the child whose breadcrumb this renders). */
  readonly sessionId: string
  /** Its display title (the dsh `displayTitleOf` chain). */
  readonly displayTitle: string
  /** The parent session (absent for a root session). */
  readonly parentSessionId: string | undefined
  /** Every listed session row (for titles and running flags). */
  readonly rows: readonly SessionSummaryRow[]
  /** Navigate to a child (the dsh `openChild`). */
  readonly onOpenChild: (childSessionId: string) => void
}

/** The dsh `SubagentSwitcherIcon` (two chevrons facing each other). */
function SwitcherIcon(): JSX.Element {
  return (
    <svg width="16" height="16" viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M5.99951 12.7L8.95546 14.9478C9.40011 15.2859 9.62244 15.455 9.87526 15.488C9.95774 15.4988 10.0413 15.4988 10.1238 15.488C10.3766 15.455 10.5989 15.2859 11.0436 14.9478L13.9995 12.7" stroke="currentColor" strokeWidth="1.5" />
      <path d="M13.9995 7.7417L11.0436 5.49387C10.5989 5.15574 10.3766 4.98668 10.1238 4.95362C10.0413 4.94283 9.95775 4.94283 9.87527 4.95362C9.62245 4.98668 9.40012 5.15574 8.95547 5.49387L5.99952 7.7417" stroke="currentColor" strokeWidth="1.5" />
    </svg>
  )
}

/** The dsh `IconChevronDownOutlineRegular`. */
function ChevronDown(): JSX.Element {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true">
      <path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

/** The dsh `IconChevronRightOutlineRegular`. */
function ChevronRight(): JSX.Element {
  return (
    <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true">
      <path d="m4.5 3 3 3-3 3" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

/** The state dot (the sample's `.stateDot` + `dotRunning`/`dotIdle`). */
function ActivityDot(props: { readonly running: boolean }): JSX.Element {
  return (
    <span
      className={`stateDot ${props.running ? 'dotRunning' : 'dotIdle'}`}
      aria-hidden="true"
    />
  )
}

/** The dsh `catalogMenuPosition`: place the portaled menu under its trigger
 * without crossing the viewport edge. */
function menuPosition(trigger: HTMLButtonElement): { readonly top: number, readonly left: number } {
  const rect = trigger.getBoundingClientRect()
  const width = Math.min(336, window.innerWidth - 32)
  return {
    top: rect.bottom + 5,
    left: Math.min(Math.max(16, rect.left), window.innerWidth - width - 16),
  }
}

/** The lineage face. */
export function SubagentLineage(props: SubagentLineageProps): JSX.Element | null {
  const [open, setOpen] = useState(false)
  const [position, setPosition] = useState<{ readonly top: number, readonly left: number }>()
  const triggerRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)

  const running = useMemo(() => {
    const flags = new Map<string, boolean>()
    for (const row of props.rows) flags.set(row.sessionId, row.running)
    return flags
  }, [props.rows])

  const rootSessionId = props.parentSessionId ?? props.sessionId
  // Subscribe to the ROOT session's catalogue: the control stream delivers it
  // as a replacement frame, and a memo over `props.rows` alone would never see
  // it (a root session whose catalogue was empty would stay `null` after its
  // first child appears, and an existing child list would freeze).
  const rootRaw = useProjection(rootSessionId, 'subagentCatalog')
  const rootCatalogue: CatalogSnapshot = useMemo(() => {
    const entries = catalogueOf(rootRaw)
    return rootRaw === undefined || entries === undefined
      ? { state: 'loading', entries: [] }
      : { state: 'ready', entries: joinActivity(entries, (id) => running.get(id)) }
  }, [rootRaw, running])
  const rows = rootCatalogue.entries
  const runningCount = rows.filter((row) => row.activity === 'running').length

  // Each expanded row's own catalogue: one subscription per listed child, so a
  // child that gains grandchildren updates its disclosure state too.
  const childCatalogueOf = useCallback(
    (sessionId: string): readonly SubagentCatalogEntry[] | undefined =>
      catalogueOf(projectionStores.store(sessionId).get('subagentCatalog')),
    [],
  )

  useEffect(() => {
    if (!open) return
    const closeOutside = (event: PointerEvent): void => {
      if (
        event.target instanceof Node
        && menuRef.current?.contains(event.target) !== true
        && triggerRef.current?.contains(event.target) !== true
      ) {
        setOpen(false)
      }
    }
    document.addEventListener('pointerdown', closeOutside)
    return () => { document.removeEventListener('pointerdown', closeOutside) }
  }, [open])

  useEffect(() => {
    if (!open) return
    const place = (): void => {
      const trigger = triggerRef.current
      if (trigger === null) return
      setPosition(menuPosition(trigger))
    }
    window.addEventListener('resize', place)
    document.addEventListener('scroll', place, true)
    return () => {
      window.removeEventListener('resize', place)
      document.removeEventListener('scroll', place, true)
    }
  }, [open])

  // A root session's switcher carries no breadcrumb: dsh renders nothing for
  // the lineage slot and puts the descendant count in the header actions band.
  const isChild = props.parentSessionId !== undefined
  // The count variant is visible only with catalogue evidence of children
  // (the dsh `visible` rule: an empty loading catalogue is not evidence).
  if (!isChild && rows.length === 0) return null

  const titleOf = (sessionId: string): string => {
    const row = props.rows.find((candidate) => candidate.sessionId === sessionId)
    return displayTitleOf(undefined, row?.cwd, sessionId)
  }

  const toggle = (): void => {
    const trigger = triggerRef.current
    if (trigger === null) return
    if (open) {
      setOpen(false)
      return
    }
    setPosition(menuPosition(trigger))
    setOpen(true)
  }

  const label = isChild
    ? `切换子智能体：${props.displayTitle}`
    : runningCount > 0
      ? `${String(runningCount)} 个子智能体，正在运行`
      : `${String(rows.length)} 个子智能体`

  const menu = open
    ? createPortal(
        <div
          ref={menuRef}
          className="saMenu"
          style={position}
          role="tree"
          aria-label="子智能体会话"
        >
          <div className="saMenuBody">
            {rows.length === 0
              ? <div className="saNotice">正在加载子智能体…</div>
              : rows.map((entry) => {
                const current = entry.id === props.sessionId
                const child = childCatalogueOf(entry.id)
                const knownLeaf = entry.mode === 'external'
                  || (child !== undefined && child.length === 0)
                const secondary = [
                  titleOf(entry.id),
                  entry.mode === 'external'
                    ? '外部任务'
                    : entry.mode === 'unknown'
                      ? '模式未知'
                      : entry.mode === 'one-shot'
                        ? '一次性'
                        : '可继续',
                  entry.activity === 'running' ? '正在运行' : '当前未运行',
                ].filter((part) => part !== '').join(' · ')
                return (
                  <div key={entry.id} className="saNode">
                    <div
                      role="treeitem"
                      tabIndex={entry.mode === 'external' ? -1 : 0}
                      aria-disabled={entry.mode === 'external' || undefined}
                      aria-level={1}
                      aria-current={current || undefined}
                      aria-expanded={knownLeaf ? undefined : false}
                      className="saRow"
                      onClick={() => {
                        if (entry.mode === 'external') return
                        props.onOpenChild(entry.id)
                        setOpen(false)
                      }}
                      onKeyDown={(event) => {
                        if (event.key !== 'Enter' && event.key !== ' ') return
                        event.preventDefault()
                        if (entry.mode === 'external') return
                        props.onOpenChild(entry.id)
                        setOpen(false)
                      }}
                    >
                      {knownLeaf
                        ? <span className="saDisclosureSpace" />
                        : <span className="saDisclosure"><ChevronRight /></span>}
                      <div className="saClickarea">
                        <span className="saRowActivitySlot">
                          <ActivityDot running={entry.activity === 'running'} />
                        </span>
                        <span className="saContent">
                          <span className={current ? 'saLabel saCurrentLabel' : 'saLabel'}>
                            {rowLabel(entry)}
                          </span>
                          <span className="saSummary">{secondary}</span>
                        </span>
                      </div>
                    </div>
                  </div>
                )
              })}
          </div>
        </div>,
        document.body,
      )
    : null

  return (
    <span className={`saRoot${isChild ? ' saSwitcherRoot' : ''}`}>
      <button
        ref={triggerRef}
        type="button"
        className={isChild ? 'saSwitcherTrigger' : 'saTrigger'}
        aria-haspopup="tree"
        aria-expanded={open}
        aria-label={label}
        onClick={toggle}
      >
        {isChild
          ? <span className="saSwitcherTitle">{props.displayTitle}</span>
          : (
            <>
              {runningCount > 0
                ? <span className="saActivitySlot"><ActivityDot running /></span>
                : null}
              <span>{`${String(rows.length)} 个子智能体`}</span>
            </>
          )}
        {isChild ? <SwitcherIcon /> : <span className={open ? 'saTriggerOpen' : undefined}><ChevronDown /></span>}
      </button>
      {menu}
    </span>
  )
}

/** How a child conversation cannot take human input (the dsh
 * `SubagentReadOnlyMatch.reason`). */
export type ReadOnlyReason = 'one-shot' | 'parent-unavailable' | 'unknown'

/** The read-only composer that replaces the normal one for an addressed
 * child (the dsh `SubagentReadOnlyComposer`), rendering the sample's
 * `.subagentComposer` geometry. */
export function SubagentReadOnlyComposer(props: {
  readonly reason: ReadOnlyReason
}): JSX.Element {
  const oneShot = props.reason === 'one-shot'
  return (
    <div className="subagentComposer" role="status">
      <span className="subagentBadge">子代理</span>
      <span>
        {oneShot
          ? '一次性任务不支持后续消息，可在这里查看完整执行记录。'
          : props.reason === 'unknown'
            ? '读取子会话后才能确定是否可继续。'
            : '父会话当前不在线，重新打开父会话后即可继续发送消息。'}
      </span>
    </div>
  )
}
