/** The slash / reference candidate menu (W6-b, REQ-FR-WEB-W6B-10; the sample
 * `slashMenu` family plus the dsh `MenuView.tsx` combobox semantics).
 *
 * The menu overlays the composer's card (`position:absolute` above it) and
 * never takes focus: the composer's input keeps the caret, rows are
 * mousedown-handled, and the highlight is exposed through
 * `aria-activedescendant` on the listbox. Both the `/` and `@` sources render
 * through this one component — the reference group simply omits its group
 * title and uses the rows' own section headings.
 */

import { Fragment, type JSX } from 'react'
import type { MenuState } from './slash/menu.ts'

/** One breadcrumb step. */
export interface MenuCrumb {
  readonly label: string
  readonly value: string
  readonly current?: boolean
}

/** The menu's presentation inputs. */
export interface SlashMenuProps {
  readonly menu: MenuState
  /** Leaf-visible group titles; a source that sets `showGroupTitle: false`
   * never appears here. */
  readonly groupTitles: Readonly<Record<string, string>>
  /** Breadcrumb trails keyed by source name. */
  readonly crumbs: ReadonlyMap<string, readonly MenuCrumb[]>
  readonly onPick: (source: string, index: number, action?: 'pick' | 'drill') => void
  readonly onCrumb: (source: string, index: number) => void
  readonly onHover: (source: string, index: number) => void
  /** The accessible label for the drill affordance. */
  readonly drillLabel?: string
}

/** DOM id of one option row (the aria-activedescendant target). */
function optionId(source: string, index: number): string {
  return `fr-slash-option-${source}-${index}`
}

/** The reference glyph for one icon token (the sample's 14px inline SVGs). */
function RowIcon({ kind }: { readonly kind: 'file' | 'folder' | 'session' }): JSX.Element {
  if (kind === 'folder') {
    return (
      <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
        <path d="M1.8 3.6c0-.7.6-1.2 1.2-1.2h2.3l1 1.3h5.7c.7 0 1.2.5 1.2 1.2v5c0 .7-.5 1.2-1.2 1.2H3c-.6 0-1.2-.5-1.2-1.2v-6.3Z" strokeLinejoin="round" />
      </svg>
    )
  }
  if (kind === 'session') {
    return (
      <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
        <path d="M13 8.2c0 2.4-2.3 4.3-5.2 4.3-.6 0-1.1-.1-1.7-.3L3.5 13.6l.6-2c-.9-.7-1.5-1.9-1.5-3.4C2.6 5.8 4.9 4 7.8 4s5.2 1.8 5.2 4.2Z" strokeLinejoin="round" />
      </svg>
    )
  }
  return (
    <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
      <path d="M3.5 1.8h5l2.5 2.5v7.9h-7.5V1.8Z" strokeLinejoin="round" />
      <path d="M8.5 1.8v2.5H11" strokeLinejoin="round" />
    </svg>
  )
}

/** The candidate menu (renders nothing while closed). */
export function SlashMenu(props: SlashMenuProps): JSX.Element | null {
  const state = props.menu
  if (!state.open) return null
  const highlight = state.highlight
  return (
    <div className="slashMenu" role="presentation" data-slash-menu="">
      {state.groups.map((group) => {
        const trail = props.crumbs.get(group.source)
        if (trail === undefined) return null
        return (
          <nav key={group.source} className="slashCrumbs" aria-label="目录">
            {trail.map((crumb, index) => (
              <Fragment key={`${String(index)}-${crumb.value}`}>
                {index > 0 ? <span className="slashCrumbSep" aria-hidden="true">›</span> : null}
                <button
                  type="button"
                  className={crumb.current === true ? 'slashCrumb slashCrumbCurrent' : 'slashCrumb'}
                  aria-current={crumb.current === true ? 'location' : undefined}
                  disabled={crumb.current === true}
                  onMouseDown={(event) => {
                    event.preventDefault()
                    props.onCrumb(group.source, index)
                  }}
                >
                  {crumb.label}
                </button>
              </Fragment>
            ))}
          </nav>
        )
      })}
      <div
        className="slashViewport"
        role="listbox"
        aria-label="命令与引用"
        aria-activedescendant={highlight !== null ? optionId(highlight.source, highlight.index) : undefined}
      >
        {state.groups.map((group) => (
          group.status === 'ready' && group.items.length === 0
            ? null
            : (
                <Fragment key={group.source}>
                  {group.showGroupTitle === false || group.items.some(item => item.section !== undefined)
                    ? null
                    : <div className="slashSectionTitle" role="presentation">{props.groupTitles[group.source] ?? group.source}</div>}
                  {group.status === 'pending' && group.items.length === 0
                    ? (
                        <div role="status" aria-label="正在加载候选项">
                          <div className="slashItem slashSkeleton"><span style={{ width: '32%' }} /></div>
                          <div className="slashItem slashSkeleton"><span style={{ width: '48%' }} /></div>
                        </div>
                      )
                    : group.items.map((item, index) => {
                        const active = highlight !== null
                          && highlight.source === group.source
                          && highlight.index === index
                        return (
                          <Fragment key={optionId(group.source, index)}>
                            {item.section !== undefined && item.section !== group.items[index - 1]?.section
                              ? <div className="slashSectionTitle" role="presentation">{item.section}</div>
                              : null}
                            <button
                              id={optionId(group.source, index)}
                              type="button"
                              role="option"
                              aria-selected={active}
                              className={active ? 'slashItem slashItemActive' : 'slashItem'}
                              data-row-name={item.name}
                              // mousedown, not click: the input keeps focus (the
                              // combobox pattern), so preventing default stops the
                              // focus steal and the pick runs before any blur teardown.
                              onMouseDown={(event) => {
                                event.preventDefault()
                                props.onPick(group.source, index)
                              }}
                              // mousemove, not mouseenter: real pointer motion
                              // moves the shared highlight; keyboard scrolling rows
                              // under a resting pointer must not steal it back.
                              onMouseMove={active ? undefined : () => { props.onHover(group.source, index) }}
                            >
                              {item.icon !== undefined
                                ? <span className="slashItemIcon" aria-hidden="true"><RowIcon kind={item.icon} /></span>
                                : null}
                              <span className="slashItemName">{item.label ?? item.name}</span>
                              {item.label !== undefined && item.label.toLowerCase() !== item.name.toLowerCase()
                                ? <span className="slashItemAlias">/{item.name}</span>
                                : null}
                              {item.description !== undefined
                                ? <span className="slashItemDesc">{item.description}</span>
                                : null}
                              {item.drill === true
                                ? (
                                    <span className="slashDrillHint" aria-hidden="true">
                                      <kbd>Tab</kbd>
                                      <span
                                        role="button"
                                        aria-label={props.drillLabel ?? '进入目录'}
                                        className="slashDrillChevron"
                                        onMouseDown={(event) => {
                                          event.preventDefault()
                                          event.stopPropagation()
                                          props.onPick(group.source, index, 'drill')
                                        }}
                                      >
                                        ›
                                      </span>
                                    </span>
                                  )
                                : null}
                            </button>
                          </Fragment>
                        )
                      })}
                </Fragment>
              )
        ))}
      </div>
    </div>
  )
}
