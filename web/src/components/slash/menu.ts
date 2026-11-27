/** One menu candidate: pure display data plus an opaque pick payload
 * (dsh `ui-input-trigger/src/types.ts` `InputTriggerCandidate`). */
export interface InputTriggerCandidate {
  /** Identity: the pick payload key, the exact-match key, and the first search key. */
  readonly name: string
  /** Display title; the name itself when absent. */
  readonly label?: string
  readonly description?: string
  /** Reference glyph token, or the caller draws nothing. */
  readonly icon?: 'file' | 'folder' | 'session'
  readonly hint?: string
  /** Optional visual heading shared by adjacent candidates. */
  readonly section?: string
  /** Opaque source-owned pick payload. */
  readonly value?: string
  /** The row offers a drill action beside the settling pick. */
  readonly drill?: boolean
}

/** One trigger source's menu group identity. */
export interface MenuSource {
  readonly name: string
  readonly showGroupTitle?: boolean
}

/** One group's settlement lifecycle. */
export type MenuGroupStatus = 'pending' | 'ready'

/** One rendered group. */
export interface MenuGroup {
  readonly source: string
  readonly showGroupTitle?: boolean
  readonly status: MenuGroupStatus
  readonly items: readonly InputTriggerCandidate[]
}

/** One highlight position. */
export interface MenuHighlight {
  readonly source: string
  readonly index: number
}

/** The menu state (dsh `MenuState`). */
export interface MenuState {
  readonly open: boolean
  readonly hit: { readonly trigger: string; readonly query: string, readonly quoted: boolean,
    readonly span: { readonly start: number; readonly end: number } } | null
  readonly generation: number
  readonly groups: readonly MenuGroup[]
  readonly highlight: MenuHighlight | null
}

/** One menu event. */
export type MenuEvent =
  | { readonly type: 'hit', readonly hit: MenuState['hit'] }
  | { readonly type: 'source-settled', readonly generation: number, readonly source: string,
      readonly items: readonly InputTriggerCandidate[] | undefined }
  | { readonly type: 'source-failed', readonly generation: number, readonly source: string }
  | { readonly type: 'move', readonly dir: 1 | -1 }
  | { readonly type: 'hover', readonly source: string, readonly index: number }
  | { readonly type: 'close' }

/** Closed rest state with generation 0. */
export const MENU_CLOSED: MenuState = { open: false, hit: null, generation: 0, groups: [], highlight: null }

/**
 * Replace the group roster with pending groups for `sources`, in order.
 * @param state - current menu state.
 * @param sources - sources registered for the hit trigger, in menu order.
 * @returns state carrying the new pending roster; highlight cleared.
 */
export function seedGroups(state: MenuState, sources: readonly MenuSource[]): MenuState {
  return {
    ...state,
    groups: sources.map(source => ({
      source: source.name,
      ...(source.showGroupTitle === false ? { showGroupTitle: false } : {}),
      status: 'pending',
      items: [],
    })),
    highlight: null,
  }
}

/** Close, preserving the generation so in-flight settlements stay droppable. */
function closed(state: MenuState): MenuState {
  return state.open || state.hit !== null || state.groups.length > 0 || state.highlight !== null
    ? { open: false, hit: null, generation: state.generation, groups: [], highlight: null }
    : state
}

/** First item of the first non-empty ready group, or null. */
function firstHighlight(groups: readonly MenuGroup[]): MenuHighlight | null {
  for (const group of groups) {
    if (group.status === 'ready' && group.items.length > 0) return { source: group.source, index: 0 }
  }
  return null
}

/** The highlight itself when it still points at a ready item, else null. */
function validHighlight(highlight: MenuHighlight | null, groups: readonly MenuGroup[]): MenuHighlight | null {
  if (highlight === null) return null
  const group = groups.find(candidate => candidate.source === highlight.source)
  return group !== undefined && group.status === 'ready' && highlight.index < group.items.length
    ? highlight
    : null
}

/** Flatten ready items into (source, index) positions in group order. */
function positions(groups: readonly MenuGroup[]): readonly MenuHighlight[] {
  const out: MenuHighlight[] = []
  for (const group of groups) {
    if (group.status !== 'ready') continue
    for (let index = 0; index < group.items.length; index++) out.push({ source: group.source, index })
  }
  return out
}

/** True when every group is ready with zero items (the auto-close condition). */
function allReadyEmpty(groups: readonly MenuGroup[]): boolean {
  return groups.every(group => group.status === 'ready' && group.items.length === 0)
}

/**
 * Pure menu reducer (dsh `menuReduce` verbatim). `hit` opens a new generation
 * over the seeded roster (null hit closes); `source-settled` outside the
 * current generation, the open menu, or the roster is dropped; a settlement
 * or failure leaving every group ready-and-empty (or no groups) auto-closes;
 * `source-failed` silently removes the group (the caller logs); `move` cycles
 * the highlight across ready items; `hover` parks it on one ready item
 * (pointer and keyboard share the single highlight — last input wins).
 *
 * @param state - current menu state.
 * @param event - menu event.
 * @returns the next state; the same reference when stale or a no-op.
 */
export function menuReduce(state: MenuState, event: MenuEvent): MenuState {
  switch (event.type) {
    case 'hit': {
      if (event.hit === null) return closed(state)
      return {
        open: true,
        hit: event.hit,
        generation: state.generation + 1,
        // Items and highlight survive the refinement (stale-while-revalidate):
        // the previous query's candidates stay rendered with the highlight
        // parked where it was while the new fetch runs, and the settled
        // generation replaces the items and revalidates the highlight
        // wholesale. Pending status still fences picks off the stale rows.
        groups: state.groups.map(group => ({ ...group, status: 'pending' as const })),
        highlight: state.highlight,
      }
    }
    case 'source-settled': {
      if (!state.open || event.generation !== state.generation) return state
      const index = state.groups.findIndex(group => group.source === event.source)
      if (index < 0) return state
      const items = event.items ?? []
      const groups = state.groups.map((group, at) =>
        at === index ? { ...group, status: 'ready' as const, items } : group)
      if (allReadyEmpty(groups)) return closed(state)
      const highlight = validHighlight(state.highlight, groups) ?? firstHighlight(groups)
      return { ...state, groups, highlight }
    }
    case 'source-failed': {
      if (!state.open || event.generation !== state.generation) return state
      if (!state.groups.some(group => group.source === event.source)) return state
      const groups = state.groups.filter(group => group.source !== event.source)
      if (groups.length === 0 || allReadyEmpty(groups)) return closed(state)
      const highlight = validHighlight(state.highlight, groups) ?? firstHighlight(groups)
      return { ...state, groups, highlight }
    }
    case 'move': {
      if (!state.open) return state
      const order = positions(state.groups)
      if (order.length === 0) return state
      const highlight = state.highlight
      const at = highlight === null
        ? -1
        : order.findIndex(item => item.source === highlight.source && item.index === highlight.index)
      const next = order[at < 0
        ? (event.dir === 1 ? 0 : order.length - 1)
        : (at + event.dir + order.length) % order.length]
      if (next === undefined) return state
      if (highlight !== null && next.source === highlight.source && next.index === highlight.index) return state
      return { ...state, highlight: next }
    }
    case 'hover': {
      if (!state.open) return state
      const target = validHighlight({ source: event.source, index: event.index }, state.groups)
      if (target === null) return state
      const highlight = state.highlight
      if (highlight !== null && highlight.source === target.source && highlight.index === target.index) return state
      return { ...state, highlight: target }
    }
    case 'close':
      return closed(state)
    default:
      return state
  }
}
