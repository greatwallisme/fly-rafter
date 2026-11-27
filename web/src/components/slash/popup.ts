/** The popupSelect shell state machine (W6-b, REQ-FR-WEB-W6B-8; dsh
 * `ui-commands/src/client/popup.ts`, headless half).
 *
 * The shell is a transient layer (never part of the input state machine): it
 * loads options once, filters them locally against its own search text, and
 * settles a selection through the context captured at open time. Draft
 * consumption and composer focus are injected callbacks — the controller
 * never touches the input machine.
 */

/** One option row of the shell. */
export interface SelectOption {
  readonly id: string
  readonly label: string
  /** Optional short marker rendered as a superscript beside the label. */
  readonly badge?: string
  readonly detail?: string
  /** Equal group names share a sticky heading; groups retain first-occurrence order. */
  readonly group?: { readonly name: string, readonly label: string }
  /** The row the shell's highlight parks on when the panel opens. */
  readonly active?: boolean
}

/** The shell's search policy. */
export type PopupSearchMode = 'substring' | 'fuzzy-label'

/** Command-owned search copy. */
export interface PopupSearchLabels {
  readonly placeholder: string
  readonly empty: string
  readonly noResults: string
}

/** The shell state (closed = render nothing). */
export interface PopupState {
  readonly open: boolean
  /** Command name the shell is open for (null while closed). */
  readonly command: string | null
  /** Options-load lifecycle; `failed` keeps the shell open for `retry()`. */
  readonly status: 'pending' | 'ready' | 'failed'
  /** Options as loaded — never re-fetched per keystroke. */
  readonly options: readonly SelectOption[]
  /** Local filter text over the loaded options. */
  readonly search: string
  /** Command-owned copy for this opening; null uses generic shell labels. */
  readonly searchLabels: PopupSearchLabels | null
  /** Search policy resolved from the command spec at opening. */
  readonly searchMode: PopupSearchMode
  /** Highlight index into the filtered row list. */
  readonly active: number
  /** A settlement is in flight: further select/search/highlight no-op. */
  readonly submitting: boolean
  /** Surfaced settlement failure (options load or onSelect); null when none. */
  readonly error: string | null
}

/** The closed rest state. */
export const POPUP_CLOSED: PopupState = {
  open: false,
  command: null,
  status: 'pending',
  options: [],
  search: '',
  searchLabels: null,
  searchMode: 'substring',
  active: 0,
  submitting: false,
  error: null,
}

/** Group rows by their caller-owned group name, without sorting groups or
 * rows. Ungrouped rows occupy one block at their first occurrence. */
export function groupOptions(options: readonly SelectOption[]): readonly {
  readonly group: SelectOption['group']
  readonly rows: readonly SelectOption[]
}[] {
  const groups = new Map<string | undefined, { group: SelectOption['group'], rows: SelectOption[] }>()
  for (const option of options) {
    const name = option.group?.name
    const existing = groups.get(name)
    if (existing !== undefined) existing.rows.push(option)
    else groups.set(name, { group: option.group, rows: [option] })
  }
  return [...groups.values()]
}

/**
 * Rank rows by label with a case-insensitive substring score (exact, then
 * prefix, then substring), preserving group order (the dsh `rankByName`
 * contract as this shell uses it).
 */
function rankByLabel(rows: readonly SelectOption[], needle: string): readonly SelectOption[] {
  const scored: { option: SelectOption, score: number, order: number }[] = []
  for (const [order, option] of rows.entries()) {
    const label = option.label.toLowerCase()
    const score = label === needle
      ? 0
      : label.startsWith(needle) ? 1 : label.includes(needle) ? 2 : -1
    if (score >= 0) scored.push({ option, score, order })
  }
  scored.sort((left, right) => left.score - right.score || left.order - right.order)
  return scored.map(entry => entry.option)
}

/**
 * Filter rows using substring matching, or rank labels within each group.
 * A blank search keeps every row; fuzzy matching preserves group order.
 * @param options - the loaded rows.
 * @param search - the shell's search text.
 * @param mode - the command's policy; defaults to substring over label and detail.
 * @returns the original option objects in the order shown and used for selection.
 */
export function filterOptions(
  options: readonly SelectOption[],
  search: string,
  mode: PopupSearchMode = 'substring',
): readonly SelectOption[] {
  const query = search.trim().toLowerCase()
  const groups = groupOptions(options)
  const ordered = groups.some(group => group.group !== undefined)
    ? groups.flatMap(group => group.rows)
    : options
  if (query === '') return ordered
  if (mode === 'fuzzy-label') {
    return groups.flatMap(group => rankByLabel(group.rows, query))
  }
  return ordered.filter(option =>
    option.label.toLowerCase().includes(query) || (option.detail?.toLowerCase().includes(query) ?? false))
}

/**
 * Highlight index for a freshly loaded row list: the row marked as the
 * current value when the live search still shows it, else the top row.
 * @returns the index, or 0 for an empty list.
 */
export function initialHighlight(options: readonly SelectOption[], search: string, mode: PopupSearchMode): number {
  const rows = filterOptions(options, search, mode)
  const active = rows.findIndex(option => option.active === true)
  return active >= 0 ? active : 0
}

/** One controller callback surface. */
export interface PopupDeps {
  /** Load the option rows once per open (retry after failure reuses the hook). */
  readonly options: (signal: AbortSignal) => Promise<readonly SelectOption[]>
  /** Settle the picked option. */
  readonly onSelect: (option: SelectOption) => void | Promise<void>
  /** Consume the open-time token after a successful settle. */
  readonly consume: () => void
  /** Return focus to the composer (successful settle and Escape close paths). */
  readonly focusComposer: () => void
  /** Publish each new state snapshot. */
  readonly publish: (state: PopupState) => void
}

/**
 * One popupSelect controller. Every mutation goes through {@link PopupController.reduce},
 * which publishes the resulting state; the caller renders from it.
 */
export class PopupController {
  private state: PopupState = POPUP_CLOSED
  private abort: AbortController | null = null
  private disposed = false
  /** Latest settlement generation; an older response never overwrites a newer one. */
  private generation = 0

  constructor(private readonly deps: PopupDeps) {}

  /** The current state snapshot. */
  snapshot(): PopupState {
    return this.state
  }

  /**
   * Open the shell for one command (dsh `PopupSelectController.open`).
   * @param command - the command name without the leading slash.
   * @param searchMode - the command's filter policy.
   * @param searchLabels - the command's localized search copy, when it has any.
   */
  open(command: string, searchMode: PopupSearchMode, searchLabels: PopupSearchLabels | null): void {
    this.stopFetch()
    const controller = new AbortController()
    this.abort = controller
    this.set({
      ...POPUP_CLOSED,
      open: true,
      command,
      status: 'pending',
      searchLabels,
      searchMode,
    })
    void this.load(controller)
  }

  /** Re-run the options load after a failure (dsh `retry`). */
  retry(): void {
    if (!this.state.open || this.state.status !== 'failed') return
    this.stopFetch()
    const controller = new AbortController()
    this.abort = controller
    this.set({ ...this.state, status: 'pending', error: null, submitting: false })
    void this.load(controller)
  }

  /** Set the local filter text and rebase the highlight to the top row. */
  setSearch(search: string): void {
    if (!this.state.open || this.state.submitting) return
    this.set({ ...this.state, search, active: 0 })
  }

  /** Move the virtual highlight with wrap-around over the filtered rows. */
  move(direction: 1 | -1): void {
    if (!this.state.open || this.state.submitting || this.state.status !== 'ready') return
    const rows = filterOptions(this.state.options, this.state.search, this.state.searchMode)
    if (rows.length === 0) return
    const next = (this.state.active + direction + rows.length) % rows.length
    if (next === this.state.active) return
    this.set({ ...this.state, active: next })
  }

  /** Park the highlight on one filtered row (pointer hover). */
  highlight(index: number): void {
    if (!this.state.open || this.state.submitting || this.state.status !== 'ready') return
    const rows = filterOptions(this.state.options, this.state.search, this.state.searchMode)
    if (index < 0 || index >= rows.length || index === this.state.active) return
    this.set({ ...this.state, active: index })
  }

  /**
   * Settle the highlighted row (dsh `select`). A settlement consumes the
   * open-time token only after the selection succeeds.
   * @param index - the filtered-row index to settle; the current highlight
   * when omitted.
   */
  async select(index?: number): Promise<void> {
    if (!this.state.open || this.state.submitting || this.state.status !== 'ready') return
    const rows = filterOptions(this.state.options, this.state.search, this.state.searchMode)
    const at = index ?? this.state.active
    const option = rows[at]
    // A load-failure row carries no group and no selectable provider; the
    // picker shows it for visibility only.
    if (option === undefined || option.group === undefined) return
    const generation = ++this.generation
    this.set({ ...this.state, submitting: true, error: null })
    try {
      await this.deps.onSelect(option)
      if (this.disposed || generation !== this.generation) return
      this.deps.consume()
      this.close({ focusComposer: true })
    } catch (error) {
      if (this.disposed || generation !== this.generation) return
      this.set({
        ...this.state,
        submitting: false,
        status: 'failed',
        error: error instanceof Error ? error.message : String(error),
      })
    }
  }

  /**
   * Close the shell.
   * @param focusComposer - whether the composer takes the keyboard back.
   */
  close(options?: { readonly focusComposer?: boolean }): void {
    this.stopFetch()
    this.set(POPUP_CLOSED)
    if (options?.focusComposer === true) this.deps.focusComposer()
  }

  /** Close on a connection reset: an in-flight settlement is voided. */
  resetConnected(): void {
    if (!this.state.open) return
    ++this.generation
    this.set({ ...this.state, status: this.state.status === 'pending' ? 'pending' : this.state.status, submitting: false })
  }

  /** Scope teardown: abort the load and stop publishing. */
  dispose(): void {
    this.disposed = true
    this.stopFetch()
  }

  /** Load the options once and park the highlight on the current row. */
  private async load(controller: AbortController): Promise<void> {
    const command = this.state.command
    const mode = this.state.searchMode
    try {
      const options = await this.deps.options(controller.signal)
      if (this.disposed || controller.signal.aborted || this.state.command !== command) return
      this.set({
        ...this.state,
        status: 'ready',
        options,
        active: initialHighlight(options, this.state.search, mode),
        error: null,
      })
    } catch (error) {
      if (this.disposed || controller.signal.aborted || this.state.command !== command) return
      this.set({
        ...this.state,
        status: 'failed',
        error: error instanceof Error ? error.message : String(error),
      })
    }
  }

  private stopFetch(): void {
    this.abort?.abort()
    this.abort = null
  }

  private set(state: PopupState): void {
    if (this.disposed) return
    this.state = state
    this.deps.publish(state)
  }
}
