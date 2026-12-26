/** The conversation header (LEDGER J1-J4; the `dom/24-turn-settled.body.html`
 * header: `# <title> · <permission mode>` with the `···`/collapse corner and a
 * `Chat` / `Trajectory` tab strip).
 *
 * The header carries the auto-title (`# ` prefix over the session title), the
 * subagent badge for a child, the running preset chip, the active permission
 * mode (`Standard mode` or the configured preset name — the dsh header's mode
 * label), the header utilities the caller supplies (job/schedule triggers), and
 * the `Chat`/`Trajectory` tabs. The tab strip renders exactly the views the
 * caller passes — this build never advertises a view it cannot draw.
 */

import type { JSX, ReactNode } from 'react'

/** One conversation view the header can switch to. */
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
  /** The permission-mode label (the dsh header's `Standard mode` / preset
   * name). Absent keeps the plain `Standard mode` default. */
  readonly modeLabel?: string
  /** The `···` corner menu seat (the session header corner). Absent renders
   * the corner trigger with no menu (a future slice owns its rows). */
  readonly corner?: ReactNode
}

/** The conversation header. */
export function SessionHeader(props: SessionHeaderProps): JSX.Element {
  const badgeTitle = props.parentTitle === undefined
    ? '子会话'
    : `子会话 · 父会话：${props.parentTitle}`
  const modeLabel = props.modeLabel ?? 'Standard mode'
  return (
    <header className="header" id="convHeader">
      <div className="headerLeading" />
      <div className="titleRow">
        <div className="titleCluster">
          <nav className="crumbs" aria-label="会话层级">
            {/* The child arm replaces the crumb with the lineage switcher
               (W5-e-2: a child's breadcrumb title becomes a dropdown); the
               root arm keeps the crumb — the switcher never erases a root
               session's title (WEB-06) — with the count trigger riding the
               same segment when the catalogue has children. */}
            {props.subagent === true && props.lineage !== undefined
              ? props.lineage
              : (
                <span className="crumbSeg">
                  <span className="crumb crumbCurrent" id="crumbTitle">
                    <span className="crumbHash" aria-hidden="true">#</span>
                    {props.title}
                  </span>
                  {props.lineage}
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
            <span className="modeLabel" data-mode-label>{modeLabel}</span>
          </nav>
          <div className="headerActions" />
        </div>
        <div className="headerUtilities">{props.utilities}</div>
        <div className="headerCorner">
          {props.corner}
        </div>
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
