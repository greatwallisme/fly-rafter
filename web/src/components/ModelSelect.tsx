/** The popupSelect shell (W6-b, REQ-FR-WEB-W6B-8; the sample `cmdSelect`
 * family plus the dsh `PopupSelectView.tsx` focus semantics).
 *
 * Unlike the slash menu (combobox — the input keeps focus), this shell HOLDS
 * focus while open: the inner search input takes it, plain typing filters the
 * loaded options locally, Enter and Tab accept the filtered highlight, up and
 * down walk it (wrapping), Escape and Shift+Tab dismiss back to the composer.
 * Any pointer interaction outside the card dismisses.
 */

import { useEffect, useMemo, useRef, type JSX } from 'react'
import { filterOptions, groupOptions, type PopupState } from './slash/popup.ts'

/** The shell's presentation inputs. */
export interface ModelSelectProps {
  readonly state: PopupState
  readonly onSearch: (text: string) => void
  readonly onMove: (direction: 1 | -1) => void
  readonly onHighlight: (index: number) => void
  readonly onSelect: () => void
  readonly onDismiss: () => void
  readonly onRetry: () => void
  /** The generic shell copy. */
  readonly labels: {
    readonly searchPlaceholder: string
    readonly searchAria: string
    readonly loading: string
    readonly applying: string
    readonly empty: string
    readonly retry: string
  }
}

/** The popupSelect card (renders nothing while closed). */
export function ModelSelect(props: ModelSelectProps): JSX.Element | null {
  const { state } = props
  const cardRef = useRef<HTMLDivElement | null>(null)
  const searchRef = useRef<HTMLInputElement | null>(null)
  const rows = useMemo(
    () => filterOptions(state.options, state.search),
    [state.options, state.search],
  )
  const groups = useMemo(() => groupOptions(rows), [rows])

  // Focus ownership: the search input grabs on open; any outside pointer
  // interaction dismisses (capture phase so the click lands after the close).
  useEffect(() => {
    if (!state.open) return
    searchRef.current?.focus()
    const onPointerDown = (event: PointerEvent): void => {
      if (cardRef.current !== null && event.target instanceof Node && cardRef.current.contains(event.target)) return
      props.onDismiss()
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    return () => { document.removeEventListener('pointerdown', onPointerDown, true) }
  }, [state.open, props])

  // The search input keeps focus while arrows move a virtual highlight, so
  // the browser never scrolls the active row into view — do it here.
  useEffect(() => {
    if (!state.open) return
    cardRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' })
  }, [state.active, state.open, rows])

  if (!state.open) return null

  const emptyLabel = state.searchLabels === null
    ? props.labels.empty
    : state.options.length === 0 ? state.searchLabels.empty : state.searchLabels.noResults

  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>): void => {
    switch (event.key) {
      case 'ArrowDown':
        event.preventDefault()
        props.onMove(1)
        return
      case 'ArrowUp':
        event.preventDefault()
        props.onMove(-1)
        return
      case 'Enter':
        event.preventDefault()
        if (state.status === 'ready' && rows.length > 0) props.onSelect()
        return
      case 'Tab':
        // With nothing to settle the keystroke stays the browser's, which is
        // how the failure strip's retry button remains reachable.
        if (!event.shiftKey && (state.status !== 'ready' || rows.length === 0)) return
        event.preventDefault()
        if (event.shiftKey) props.onDismiss()
        else props.onSelect()
        return
      case 'Escape':
        event.preventDefault()
        props.onDismiss()
        return
      default:
    }
  }

  let optionIndex = 0
  return (
    <div
      ref={cardRef}
      className="cmdSelect"
      aria-label="模型选择"
      data-popup-select=""
      onKeyDown={onKeyDown}
    >
      <input
        ref={searchRef}
        className="cmdSearch"
        type="text"
        placeholder={state.searchLabels?.placeholder ?? props.labels.searchPlaceholder}
        aria-label={props.labels.searchAria}
        value={state.search}
        readOnly={state.submitting}
        onChange={(event) => { props.onSearch(event.currentTarget.value) }}
      />
      {state.error !== null
        ? (
            <div className="cmdError" role="alert">
              <span>{state.error}</span>
              {state.status === 'failed'
                ? <button type="button" className="cmdRetry" onClick={props.onRetry}>{props.labels.retry}</button>
                : null}
            </div>
          )
        : null}
      {state.status === 'pending' ? <div className="cmdStatus">{props.labels.loading}</div> : null}
      {state.submitting ? <div className="cmdStatus">{props.labels.applying}</div> : null}
      {state.status === 'ready' && rows.length === 0 ? <div className="cmdStatus">{emptyLabel}</div> : null}
      {state.status === 'ready'
        ? (
            <div role="listbox" aria-label="模型匹配项" className="cmdViewport">
              {groups.map(({ group, rows: groupRows }) => {
                const start = optionIndex
                optionIndex += groupRows.length
                return (
                  <div key={group === undefined ? `ungrouped-${String(start)}` : `group:${group.name}`}>
                    {group !== undefined ? <div className="cmdGroupTitle" role="presentation">{group.label}</div> : null}
                    {groupRows.map((option, within) => {
                      const index = start + within
                      const active = index === state.active
                      return (
                        <div
                          key={option.id}
                          role="option"
                          aria-selected={active}
                          className={active ? 'cmdRow cmdRowActive' : 'cmdRow'}
                          data-row-id={option.id}
                          onClick={() => {
                            // A failure row carries no group: it is listed for
                            // visibility and never settles a selection.
                            if (option.group === undefined) return
                            props.onHighlight(index)
                            props.onSelect()
                          }}
                          onMouseEnter={() => { props.onHighlight(index) }}
                        >
                          <span className="cmdLabel">{option.label}</span>
                          {option.badge !== undefined ? <sup className="cmdBadge">{option.badge}</sup> : null}
                          {option.detail !== undefined ? <span className="cmdDetail">{option.detail}</span> : null}
                          {option.active === true ? <span className="cmdCheck" aria-hidden="true">✓</span> : null}
                        </div>
                      )
                    })}
                  </div>
                )
              })}
            </div>
          )
        : null}
    </div>
  )
}
