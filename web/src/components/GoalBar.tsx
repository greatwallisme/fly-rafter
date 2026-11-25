/** The goal bar (W3-c; dsh `GoalDock`/`GoalBar` + sample geometry,
 * conversation.css 919-1041 verbatim class set).
 *
 * A present goal shows the goal glyph, a phase label, the truncated
 * objective, and icon actions — resume when active-disarmed or paused, edit
 * (inline form in the same strip), and clear. Goal creation lives on the
 * `/goal` command, not here: loading (undefined), no goal (null), and
 * complete goals render nothing. The durable goal arrives as one FLAT goal
 * view (the dsh `GoalView`: id/revision/objective/phase at the top level —
 * the `goal.goals.get` wire answer); process-local activation arrives
 * through the `goal/activation-changed` subscription matched to the exact
 * goal identity (the dsh `GoalDock` id+revision gate) and the
 * `goals.get` live read.
 */

import { useEffect, useRef, useState, type JSX } from 'react'
import { ApiError, type GoalRef, type GoalViewValue, type InteractionApi } from '../api/index.ts'

/** The goal bar's presentation inputs. */
export interface GoalBarProps {
  /** Current goal view; undefined = capability absent or loading, null = no
   * goal set. The dsh `GoalView` flat shape (the snapshot fields at the top
   * level plus the rounds/timestamps and activation). */
  readonly goal: GoalViewValue | null | undefined
  /** Process-local continuation activation (absent while no edge matched). */
  readonly activation?: 'armed' | 'disarmed'
  readonly interactions: InteractionApi
  readonly sessionId: string
  /** Notifies the host that one mutation committed with a fresh view (the
   * durable value refresh; the dsh projection frame equivalent). */
  readonly onGoalRefreshed?: (goal: GoalViewValue | null) => void
}

/** The strip label per visible phase (the dsh zh dictionary verbatim). */
const PHASE_LABELS: Readonly<Record<'active' | 'paused' | 'blocked', string>> = {
  active: '进行中的目标',
  paused: '已暂停的目标',
  blocked: '受阻的目标',
}

/** The strip label for an active goal using its process-local activation
 * (the dsh `activeLabel`: disarmed renders the paused wording). */
function activeLabel(activation: 'armed' | 'disarmed' | undefined): string {
  if (activation === 'disarmed') return '已暂停的目标'
  return PHASE_LABELS.active
}

/** The goal dock (`.goalDock` face). */
export function GoalBar(props: GoalBarProps): JSX.Element | null {
  const { goal, interactions, sessionId } = props
  const [editing, setEditing] = useState(false)
  const [draft, setDraft] = useState('')
  const [pending, setPending] = useState(false)
  const [actionError, setActionError] = useState<string | null>(null)
  const [clearedGoalId, setClearedGoalId] = useState<string | null>(null)
  const pendingRef = useRef(false)

  // A new goal identity (cleared/completed/replaced externally) invalidates
  // the local edit state: without the reset a surviving draft's Enter would
  // write over the NEW goal (the dsh comment verbatim).
  const goalId = goal?.id
  useEffect(() => {
    setEditing(false)
    setActionError(null)
    setClearedGoalId(null)
  }, [goalId])

  // React state disables the controls on the next render; the ref closes
  // the same-render window so rapid clicks cannot submit the same CAS twice.
  const runAction = async (
    action: () => Promise<{ goal: GoalViewValue } | Record<string, unknown>>,
  ): Promise<boolean> => {
    if (pendingRef.current) return false
    pendingRef.current = true
    setPending(true)
    setActionError(null)
    try {
      const reply = await action()
      // The mutated goal arrives in the reply (the dsh projection frame
      // equivalent): refresh the durable value so the next CAS ref is the
      // fresh revision.
      const next = (reply as { goal?: GoalViewValue | null }).goal
      if (next !== undefined) props.onGoalRefreshed?.(next)
      return true
    } catch (error) {
      if (error instanceof ApiError) setActionError(`${error.message} (${error.code})`)
      else setActionError(error instanceof Error ? error.message : String(error))
      return false
    } finally {
      pendingRef.current = false
      setPending(false)
    }
  }

  const refOf = (value: GoalViewValue): GoalRef => ({
    id: value.id,
    revision: value.revision,
  })

  const handleEdit = async (): Promise<void> => {
    if (goal === null || goal === undefined) return
    const trimmed = draft.trim()
    if (trimmed === '') return
    const ok = await runAction(() => interactions.goalsEdit({
      agentId: sessionId,
      ref: refOf(goal),
      request: { objective: trimmed },
    }))
    if (ok) setEditing(false)
  }

  const handleClear = async (clearedId: string): Promise<void> => {
    if (goal === null || goal === undefined) return
    const ok = await runAction(() => interactions.goalsClear({ agentId: sessionId, ref: refOf(goal) }))
    if (ok) {
      setClearedGoalId(clearedId)
      props.onGoalRefreshed?.(null)
    }
  }

  // The inline editor's key face (the dsh InlineEditor): Escape cancels;
  // Enter saves unless shift-held or an IME composition is in flight
  // (keyCode 229 is the legacy composition signal engines emit without
  // isComposing).
  const editorKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>): void => {
    if (event.key === 'Escape') {
      setEditing(false)
      return
    }
    const composing =
      event.nativeEvent.isComposing ||
      Reflect.get(event.nativeEvent, 'keyCode') === 229
    if (event.key !== 'Enter' || event.shiftKey || composing) return
    event.preventDefault()
    void handleEdit()
  }

  // Loading, absent, and complete goals have no strip at all.
  if (goal === undefined || goal === null || goal.phase === 'complete' || goal.id === clearedGoalId) {
    return null
  }

  if (editing) {
    return (
      <div className="goalDock" data-goal-bar>
        <div className="goalBar goalEditBar">
          <textarea
            className="goalInlineEditor"
            aria-label="目标文本"
            value={draft}
            rows={1}
            autoFocus
            onChange={(event) => { setDraft(event.target.value) }}
            onKeyDown={editorKeyDown}
          />
          {actionError !== null && <span className="goalError" role="alert">{actionError}</span>}
          <div className="goalActions">
            <button
              type="button"
              className="goalIconBtn"
              onClick={() => { void handleEdit() }}
              disabled={pending || draft.trim() === ''}
              aria-label="保存目标"
              title="保存"
            >
              <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true"><path d="m3 7.5 3 3L11 4.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
            </button>
            <button
              type="button"
              className="goalIconBtn"
              onClick={() => { setEditing(false) }}
              disabled={pending}
              aria-label="取消编辑"
              title="取消"
            >
              <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true"><path d="m4 4 6 6M10 4l-6 6" strokeLinecap="round" /></svg>
            </button>
          </div>
        </div>
      </div>
    )
  }

  const title = goal.phase === 'blocked' ? goal.blockedReason?.message : undefined
  const label = goal.phase === 'active' ? activeLabel(props.activation) : PHASE_LABELS[goal.phase]
  const showResume = goal.phase === 'paused'
    || (goal.phase === 'active' && props.activation === 'disarmed')
  return (
    <div className="goalDock" data-goal-bar>
      <div className="goalBar" title={title ?? ''}>
        <span className="goalGlyph" aria-hidden="true">
          <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="7" cy="7" r="4.8" /><circle cx="7" cy="7" r="1.6" /></svg>
        </span>
        <span className="goalLabel">{label}</span>
        <span className="goalObjective">{goal.objective}</span>
        {actionError !== null && <span className="goalError" role="alert">{actionError}</span>}
        <div className="goalActions">
          {goal.phase === 'active' && props.activation === 'armed' && (
            <button
              type="button"
              className="goalIconBtn"
              disabled={pending}
              onClick={() => { void runAction(() => interactions.goalsPause({ agentId: sessionId, ref: refOf(goal) })) }}
              aria-label="暂停目标"
              title="暂停目标"
            >
              <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d="M5 3.5v7M9 3.5v7" strokeLinecap="round" /></svg>
            </button>
          )}
          {showResume && (
            <button
              type="button"
              className="goalIconBtn"
              disabled={pending}
              onClick={() => { void runAction(() => interactions.goalsResume({ agentId: sessionId, ref: refOf(goal) })) }}
              aria-label="恢复目标"
              title="恢复目标"
            >
              <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true"><path d="M8 14.5C11.59 14.5 14.5 11.59 14.5 8C14.5 4.41 11.59 1.5 8 1.5C4.41 1.5 1.5 4.41 1.5 8C1.5 11.59 4.41 14.5 8 14.5Z" /><path d="M10.33 7.91C10.4 7.95 10.4 8.05 10.33 8.09L6.78 10.14C6.72 10.17 6.63 10.13 6.63 10.05L6.63 5.95C6.63 5.87 6.72 5.83 6.78 5.86L10.33 7.91Z" /></svg>
            </button>
          )}
          <button
            type="button"
            className="goalIconBtn"
            disabled={pending}
            onClick={() => { setDraft(goal.objective); setEditing(true) }}
            aria-label="编辑目标"
            title="编辑目标"
          >
            <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="m8.5 2.5 3 3L5 12H2v-3l6.5-6.5Z" strokeLinejoin="round" /></svg>
          </button>
          <button
            type="button"
            className="goalIconBtn"
            disabled={pending}
            onClick={() => { void handleClear(goal.id) }}
            aria-label="清除目标"
            title="清除目标"
          >
            <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4h9M5.5 4V2.8h3V4M3.5 4l.6 7.2h5.8l.6-7.2" strokeLinecap="round" strokeLinejoin="round" /></svg>
          </button>
        </div>
      </div>
    </div>
  )
}
