/** The conversation header (W5-e-0b; sample `convHeader` DOM transcribed
 * value-for-value from `doc/appendix-web-sample/index.html` + `conversation.css`).
 *
 * The header carries the lineage crumbs (the session display title), the
 * subagent badge when the addressed session is a child, the header utilities
 * the caller supplies (the job and schedule triggers live there per the
 * sample), and the view tabs. The tab strip renders exactly the views the
 * caller passes — this build never advertises a view it cannot draw (the
 * sample's trajectory/log panes belong to slices that have not landed).
 */

import type { JSX, ReactNode } from 'react'

/** One center-column view the header can switch to. */
export interface ConversationView {
  readonly id: string
  readonly label: string
}

/** The header's presentation inputs. */
export interface SessionHeaderProps {
  /** The session display title (the dsh `displayTitleOf` chain). */
  readonly title: string
  /** The parent session's title when this session is a subagent child. */
  readonly parentTitle?: string
  /** Whether the addressed session is a subagent child (the badge arm). */
  readonly subagent?: boolean
  /** The session's running preset id (the `agentPreset` projection); a
   * session composing none renders no chip (the dsh `AgentPresetLabel`
   * absent arm). */
  readonly agentPreset?: string
  /** The lineage switcher (a child's breadcrumb dropdown; W5-e-2). Absent
   * keeps the plain crumb — a root session renders no switcher at all. */
  readonly lineage?: ReactNode
  /** The views this build can draw, in tab order. */
  readonly views: readonly ConversationView[]
  readonly view: string
  readonly onView: (view: string) => void
  /** The header utilities seat (the job/schedule triggers). */
  readonly utilities?: ReactNode
}

/** The conversation header. */
export function SessionHeader(props: SessionHeaderProps): JSX.Element {
  const badgeTitle = props.parentTitle === undefined
    ? '子会话'
    : `子会话 · 父会话：${props.parentTitle}`
  return (
    <header className="header" id="convHeader">
      <div className="headerLeading" />
      <div className="titleRow">
        <div className="titleCluster">
          <nav className="crumbs" aria-label="会话层级">
            {props.lineage !== undefined
              ? props.lineage
              : (
                <span className="crumbSeg">
                  <span className="crumb crumbCurrent" id="crumbTitle">{props.title}</span>
                </span>
              )}
            {props.subagent === true
              ? <span className="subagentBadge" title={badgeTitle}>子代理</span>
              : null}
            {props.agentPreset !== undefined
              ? (
                  <span
                    className="subagentBadge"
                    data-agent-preset={props.agentPreset}
                    title={`本会话运行 preset：${props.agentPreset}`}
                  >
                    {props.agentPreset}
                  </span>
                )
              : null}
          </nav>
          <div className="headerActions" />
        </div>
        <div className="headerUtilities">{props.utilities}</div>
        <div className="headerCorner" />
      </div>
      <div className="tabs" role="tablist" data-conversation-tabs="">
        {props.views.map((view) => {
          const active = view.id === props.view
          return (
            <button
              key={view.id}
              type="button"
              className={active ? 'tab tabActive' : 'tab'}
              role="tab"
              aria-selected={active}
              data-view={view.id}
              onClick={() => { props.onView(view.id) }}
            >
              {view.label}
            </button>
          )
        })}
      </div>
    </header>
  )
}
