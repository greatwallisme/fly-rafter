/** The composer's trigger menu session (W6-b, REQ-FR-WEB-W6B-3/4/6/7/10).
 *
 * One session owns the trigger hit, the menu reduction, the per-source
 * candidate fetch, and the pick paths; the composer renders from the snapshot
 * and routes keys through {@link MenuSession.arbitrate} before its own submit
 * handling. The popupSelect shell is NOT here: it holds focus and its own
 * state machine, so the composer owns it next to the model directory (a menu
 * and a popup never coincide — opening either closes the other).
 */

import { detectTrigger, type TriggerGuard, type TriggerHit } from './detect.ts'
import {
  MENU_CLOSED,
  menuReduce,
  seedGroups,
  type InputTriggerCandidate,
  type MenuEvent,
  type MenuState,
  type MenuSource,
} from './menu.ts'
import { claimToken, type Contribution, type HostDescriptor } from './catalogue.ts'
import { matchEnter, pickFromMenu, type PickOutcome } from './pick.ts'
import type { InputTriggerCrumb } from '../reference/at-token.ts'

/** One candidate source: the `/` command catalogue and the `@` reference
 * source share this menu machinery. */
export interface CandidateSource {
  readonly name: string
  readonly trigger: '/' | '@'
  readonly showGroupTitle?: boolean
  /** Fetch the rows for one hit; the signal is superseded on query change.
   * `drilled` is the pipeline-owned fact (dsh `HeaderRequest.drilled`): true
   * while this menu was opened or last re-scoped by a drill pick, so a query
   * typed after a drill still reads as drilled. */
  candidates(hit: TriggerHit, drilled: boolean, signal: AbortSignal): Promise<readonly InputTriggerCandidate[]>
  /** The breadcrumb trail for this hit, when the source publishes one. */
  header?(hit: TriggerHit, drilled: boolean): readonly InputTriggerCrumb[] | undefined
}

/** The menu session's presentation state. */
export interface MenuSnapshot {
  readonly menu: MenuState
  /** Group titles keyed by source name (title-bearing sources only). */
  readonly groupTitles: Readonly<Record<string, string>>
  readonly crumbs: ReadonlyMap<string, readonly InputTriggerCrumb[]>
}

/** The composer hooks the session calls. */
export interface MenuCallbacks {
  /** Replace one draft span with `text` and place the caret at its end. */
  readonly replaceSpan: (span: { readonly start: number; readonly end: number }, text: string) => void
  /** Run one `commands/execute` line and surface the outcome. */
  readonly execute: (line: string) => Promise<void>
  /** Open the popupSelect for one client-owned command. */
  readonly openPopup: (name: string) => void
  /** Surface a refusal (an attachment refusal, or a catalogue read failure). */
  readonly notice: (message: string) => void
}

/** The trigger menu session. */
export class MenuSession {
  private snapshotValue: MenuSnapshot = { menu: MENU_CLOSED, groupTitles: {}, crumbs: new Map() }
  private hit: TriggerHit | null = null
  private fetchAbort: AbortController | null = null
  /** Whether the open menu was reached by a drill pick; cleared with the menu
   * (dsh `InputTriggerController.drilled`, the pipeline-owned header fact). */
  private drilled = false

  /**
   * @param sources - the registered candidate sources.
   * @param contributions - the client-owned contributions, recomputed per
   * synthesis (their availability is a live capability fact).
   * @param catalogOf - the host catalogue read for the active session.
   * @param acceptsAttachments - whether one host command accepts attachments.
   * @param callbacks - the composer hooks.
   * @param publish - called with each new snapshot.
   */
  constructor(
    private readonly sources: readonly CandidateSource[],
    private readonly contributions: () => readonly Contribution[],
    private readonly catalogOf: (signal: AbortSignal) => Promise<readonly HostDescriptor[]>,
    private readonly acceptsAttachments: (name: string) => boolean,
    private readonly callbacks: MenuCallbacks,
    private readonly publish: (snapshot: MenuSnapshot) => void,
  ) {}

  /** The current snapshot. */
  snapshot(): MenuSnapshot {
    return this.snapshotValue
  }

  /** The trigger guard for one input phase (a read-only child is `frozen`). */
  static guard(readOnly: boolean): TriggerGuard {
    return { tier: readOnly ? 'frozen' : 'plain' }
  }

  /**
   * Feed one draft/caret change through trigger detection and drive the menu
   * (dsh `InputTriggerController.track`).
   */
  track(draft: string, caret: number, guard: TriggerGuard): void {
    const hit = detectTrigger(draft, caret, guard)
    if (hit === null) {
      this.hit = null
      this.drilled = false
      this.stopFetch()
      this.reduce({ type: 'close' })
      return
    }
    const previous = this.snapshotValue.menu
    const same = previous.open
      && previous.hit !== null
      && previous.hit.trigger === hit.trigger
      && previous.hit.query === hit.query
      && previous.hit.quoted === hit.quoted
      && previous.hit.span.start === hit.span.start
      && previous.hit.span.end === hit.span.end
    this.hit = hit
    if (same) return
    const roster = this.sources.filter(source => source.trigger === hit.trigger)
    if (roster.length === 0) {
      this.drilled = false
      this.reduce({ type: 'close' })
      return
    }
    if (!previous.open || previous.hit === null || previous.hit.trigger !== hit.trigger) {
      this.drilled = false
      this.emit({ menu: seedGroups(previous, roster as readonly MenuSource[]) })
    }
    this.reduce({
      type: 'hit',
      hit: { trigger: hit.trigger, query: hit.query, quoted: hit.quoted, span: hit.span },
    })
    this.refreshHeaders(hit, roster)
    this.fetchCandidates(hit, roster)
  }

  /** Dismiss the menu (pointer outside, Escape, or a settled pick). */
  dismiss(): void {
    this.stopFetch()
    this.drilled = false
    this.reduce({ type: 'close' })
  }

  /**
   * Keyboard arbitration while the menu is open (dsh `arbitrate`).
   * @returns whether the key was consumed by the menu.
   */
  arbitrate(key: 'up' | 'down' | 'escape' | 'enter' | 'tab' | 'tabBack', composing: boolean): boolean {
    if (composing) return false
    const state = this.snapshotValue.menu
    if (!state.open) return false
    switch (key) {
      case 'up':
        this.reduce({ type: 'move', dir: -1 })
        return true
      case 'down':
        this.reduce({ type: 'move', dir: 1 })
        return true
      case 'escape':
      case 'tabBack':
        // Escape leaves, and Shift+Tab leaves with it: the exit gesture never
        // settles a candidate, so it cannot consume or rewrite the draft.
        this.dismiss()
        return true
      case 'enter': {
        if (state.highlight === null) return false
        const group = state.groups.find(candidate => candidate.source === state.highlight?.source)
        // A refinement keeps the stale rows visible while the next fetch is
        // pending; Enter then neither picks the stale row nor falls through to
        // submit — an explicit no-op until the group is ready.
        if (group === undefined || group.status !== 'ready') return true
        this.pick(state.highlight.source, state.highlight.index)
        return true
      }
      case 'tab': {
        if (state.highlight === null) return false
        const group = state.groups.find(candidate => candidate.source === state.highlight?.source)
        if (group === undefined || group.status !== 'ready') return true
        const item = group.items[state.highlight.index]
        if (item === undefined) return false
        this.pick(state.highlight.source, state.highlight.index, item.drill === true ? 'drill' : 'pick')
        return true
      }
      default:
        return false
    }
  }

  /** Park the shared highlight (pointer hover). */
  hover(source: string, index: number): void {
    this.reduce({ type: 'hover', source, index })
  }

  /** Pick one row (pointer mousedown, or keyboard settle). */
  pick(source: string, index: number, action: 'pick' | 'drill' = 'pick'): void {
    const state = this.snapshotValue.menu
    const hit = this.hit
    if (!state.open || hit === null) return
    const group = state.groups.find(candidate => candidate.source === source)
    if (group === undefined || group.status !== 'ready') return
    const candidate = group.items[index]
    if (candidate === undefined) return
    if (source === 'reference') {
      this.pickReference(candidate, hit, action)
      return
    }
    this.pickCommand(candidate, hit)
  }

  /** Pick one breadcrumb (the drill path back to a parent directory). */
  pickCrumb(source: string, index: number): void {
    const hit = this.hit
    const crumb = this.snapshotValue.crumbs.get(source)?.[index]
    if (hit === null || crumb === undefined || crumb.current === true) return
    this.pickReference({ name: crumb.label, value: crumb.value }, hit, 'drill')
  }

  /**
   * Enter-time adjudication (dsh `matchEnter`), run before the composer
   * submits. A consumed answer prevents the submit.
   * @returns whether the draft was consumed as a command.
   * @throws Error with the attachment refusal text (the composer surfaces it
   * and keeps the draft).
   */
  async adjudicateEnter(line: string, attachments: number): Promise<boolean> {
    const catalog = await this.catalogOf(new AbortController().signal)
    const outcome = matchEnter(
      { line, attachments, acceptsAttachments: this.acceptsAttachments },
      catalog,
      this.contributions().map(item => item.name),
    )
    if (outcome === undefined) return false
    this.dismiss()
    await this.applyOutcome(outcome, line, this.hit?.span)
    return true
  }

  /** Release every in-flight fetch (scope teardown). */
  dispose(): void {
    this.stopFetch()
  }

  private pickCommand(candidate: InputTriggerCandidate, hit: TriggerHit): void {
    void this.catalogOf(new AbortController().signal).then(
      (catalog) => {
        const outcome = pickFromMenu(candidate.name, catalog, this.contributions().map(item => item.name), claimToken)
        this.dismiss()
        // A menu pick consumes the trigger span before running.
        this.callbacks.replaceSpan(hit.span, '')
        void this.applyOutcome(outcome, candidate.name, undefined)
      },
      (error: unknown) => {
        this.callbacks.notice(error instanceof Error ? error.message : String(error))
      },
    )
  }

  private pickReference(candidate: InputTriggerCandidate, hit: TriggerHit, action: 'pick' | 'drill'): void {
    const parsed = parseReferenceValue(candidate.value)
    if (parsed === undefined) return
    // A directory row carries two verbs: the drill action keeps the literal
    // descent text and the open menu, while the settling pick resolves it.
    if (action === 'drill' && parsed.fileKind === 'directory') {
      // The drill records the pipeline-owned fact before the composer applies
      // the descent; the composer's re-track reads it, so the fresh (deeper)
      // query still publishes a breadcrumb header — a query typed by hand
      // never does (dsh `InputTriggerController.settle`).
      this.drilled = true
      this.callbacks.replaceSpan(hit.span, parsed.mention)
      return
    }
    this.dismiss()
    this.callbacks.replaceSpan(hit.span, parsed.mention)
  }

  private async applyOutcome(
    outcome: PickOutcome,
    line: string,
    span: { readonly start: number; readonly end: number } | undefined,
  ): Promise<void> {
    if (outcome === undefined) return
    if (outcome.kind === 'owned') {
      this.callbacks.openPopup(outcome.name)
      return
    }
    if (outcome.kind === 'execute') {
      await this.callbacks.execute(outcome.line)
      return
    }
    // A claim keeps `/<catalogue name>` in the draft and submits whatever
    // arguments the line carried after its leading token.
    const trimmed = line.trim()
    const separator = trimmed.search(/\s/u)
    const args = separator === -1 ? '' : trimmed.slice(separator + 1)
    if (span !== undefined) this.callbacks.replaceSpan(span, `/${outcome.name} `)
    await this.callbacks.execute(args === '' ? `/${outcome.name}` : `/${outcome.name} ${args}`)
  }

  private reduce(event: MenuEvent): void {
    const next = menuReduce(this.snapshotValue.menu, event)
    if (next === this.snapshotValue.menu) return
    // The drill fact is per-menu: a close (auto-close on every-ready-empty, a
    // settled pick, an explicit dismiss) clears it so a later menu does not
    // inherit a stale trail (dsh `InputTriggerController.reduce`).
    if (!next.open) this.drilled = false
    this.emit({ menu: next })
  }

  private refreshHeaders(hit: TriggerHit, roster: readonly CandidateSource[]): void {
    const crumbs = new Map<string, readonly InputTriggerCrumb[]>()
    for (const source of roster) {
      const trail = source.header?.({ ...hit }, this.drilled)
      if (trail !== undefined && trail.length > 0) crumbs.set(source.name, trail)
    }
    this.emit({ crumbs })
  }

  private fetchCandidates(hit: TriggerHit, roster: readonly CandidateSource[]): void {
    this.stopFetch()
    const controller = new AbortController()
    this.fetchAbort = controller
    const generation = this.snapshotValue.menu.generation
    const drilled = this.drilled
    for (const source of roster) {
      void source.candidates({ ...hit }, drilled, controller.signal).then(
        (items) => {
          if (controller.signal.aborted) return
          this.reduce({ type: 'source-settled', generation, source: source.name, items })
        },
        (error: unknown) => {
          if (controller.signal.aborted) return
          // A faulty source drops with a record (dsh's candidate-failure
          // policy): the menu keeps the other groups.
          console.error(`[slash] source "${source.name}" candidates failed:`, error)
          this.reduce({ type: 'source-failed', generation, source: source.name })
        },
      )
    }
  }

  private stopFetch(): void {
    this.fetchAbort?.abort()
    this.fetchAbort = null
  }

  private emit(patch: Partial<MenuSnapshot>): void {
    const groupTitles: Record<string, string> = {}
    for (const source of this.sources) {
      if (source.showGroupTitle !== false) groupTitles[source.name] = source.name === 'command' ? '指令' : source.name
    }
    this.snapshotValue = { ...this.snapshotValue, groupTitles, ...patch }
    this.publish(this.snapshotValue)
  }
}

/** The reference row payload's mention half. */
interface ReferenceValue {
  readonly fileKind?: 'file' | 'directory'
  readonly mention: string
}

function parseReferenceValue(value: string | undefined): ReferenceValue | undefined {
  if (value === undefined) return undefined
  try {
    const parsed = JSON.parse(value) as {
      readonly fileKind?: 'file' | 'directory'
      readonly mention?: string
    }
    if (typeof parsed.mention !== 'string') return undefined
    return { ...(parsed.fileKind === undefined ? {} : { fileKind: parsed.fileKind }), mention: parsed.mention }
  } catch {
    return undefined
  }
}
