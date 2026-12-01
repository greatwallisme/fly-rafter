/**
 * GoalBar: the goal indicator docked above the message composer (input dock
 * strip; the dsh `ui-goal/src/client/GoalBar.tsx` port). A present goal shows
 * a goal glyph, a phase label, the truncated objective, and icon actions —
 * resume when active-disarmed or paused, edit (inline form in the same strip),
 * and clear. Goal creation lives on the `/goal` command, not here: loading
 * (undefined), no goal (null), and complete goals render nothing.
 *
 * Process-local activation arrives as a plain prop (fr reads the live
 * `goals.get` + the `goal/activation-changed` notification in its store); the
 * durable value arrives as the flat goal view. Mutations return a
 * {@link GoalActionResult} rendered inline on failure, exactly as dsh's strip
 * does (the projection frame refreshes the value through `onGoalRefreshed`).
 */

import { useCallback, useEffect, useRef, useState } from 'react'
import {
  IconCheckOutlineRegular, IconCloseOutlineRegular, IconEditOutlineRegular, IconGoalOutlineRegular,
  IconPauseOutlineRegular, IconPlayOutlineRegular, IconTrashOutlineRegular, InlineEditor, Tooltip,
} from '../ui-primitives/index.ts'
import type { GoalViewValue, InteractionApi } from '../../api/index.ts'
import css from './GoalBar.module.css'

/** The goal strip glyph/label dictionary (the dsh `goal` namespace zh arm). */
export const goalZh = {
  'phase.active': '进行中的目标',
  'phase.active.disarmed': '已暂停的目标',
  'phase.paused': '已暂停的目标',
  'phase.blocked': '受阻的目标',
  'objective.aria': '目标内容',
  'action.save': '保存目标',
  'action.cancel': '取消编辑',
  'action.pause': '暂停目标',
  'action.resume': '恢复目标',
  'action.edit': '编辑目标',
  'action.clear': '清除目标',
} as const

type GoalKey = keyof typeof goalZh

function goalT(key: GoalKey): string {
  return goalZh[key]
}

/** The dock strip's mutation seat. */
export interface GoalBarActions {
  onEdit: (objective: string) => Promise<GoalActionResult>
  onPause: () => Promise<GoalActionResult>
  onResume: () => Promise<GoalActionResult>
  onClear: () => Promise<GoalActionResult>
}

/** The settled outcome one goal mutation renders inline (failure only). */
export interface GoalActionResult {
  readonly ok: boolean
  readonly error?: { readonly code: string, readonly message: string }
}

/** The dock strip's props. */
export interface GoalBarProps extends GoalBarActions {
  /** Current goal view; undefined = capability absent or loading, null = no goal. */
  goal: GoalViewValue | null | undefined
  /** Process-local continuation activation; absent while the live read is pending. */
  activation?: 'armed' | 'disarmed'
  t?: (key: GoalKey) => string
}

/** Strip label keys per visible phase; complete goals render nothing. */
const PHASE_LABELS = {
  active: 'phase.active',
  paused: 'phase.paused',
  blocked: 'phase.blocked',
} as const satisfies Record<string, GoalKey>

/** Strip label for an active goal using its process-local activation. */
function activeLabel(activation: 'armed' | 'disarmed' | undefined, t: (key: GoalKey) => string): string {
  if (activation === 'disarmed') return t('phase.active.disarmed')
  return t(PHASE_LABELS.active)
}

export function GoalBar({ goal, activation, onEdit, onPause, onResume, onClear, t = goalT }: GoalBarProps): JSX.Element | null {
  const [editing, setEditing] = useState(false)
  const [draft, setDraft] = useState('')
  const [pending, setPending] = useState(false)
  const [actionError, setActionError] = useState<string | null>(null)
  const [clearedGoalId, setClearedGoalId] = useState<GoalViewValue['id'] | null>(null)
  const pendingRef = useRef(false)

  // A new goal identity (cleared/completed/replaced externally) invalidates the
  // local edit state: without the reset a surviving draft's Enter would write
  // over the NEW goal.
  const goalId = goal?.id
  useEffect(() => {
    setEditing(false)
    setActionError(null)
    setClearedGoalId(null)
  }, [goalId])

  // React state disables the controls on the next render; the ref closes the
  // same-render window so rapid clicks cannot submit the same CAS twice.
  const runAction = useCallback(async (action: () => Promise<GoalActionResult>): Promise<GoalActionResult | undefined> => {
    if (pendingRef.current) return undefined
    pendingRef.current = true
    setPending(true)
    setActionError(null)
    const result = await action()
    pendingRef.current = false
    setPending(false)
    if (!result.ok) setActionError(`${result.error?.message ?? ''} (${result.error?.code ?? ''})`)
    return result
  }, [])

  const handleEdit = useCallback(async () => {
    const trimmed = draft.trim()
    if (trimmed === '') return
    const result = await runAction(() => onEdit(trimmed))
    if (result?.ok) setEditing(false)
  }, [draft, onEdit, runAction])

  const handleClear = useCallback(async (clearedId: GoalViewValue['id']) => {
    const result = await runAction(onClear)
    if (result?.ok) setClearedGoalId(clearedId)
  }, [onClear, runAction])

  // Loading, absent, and complete goals have no strip at all.
  if (goal === undefined || goal === null || goal.phase === 'complete' || goal.id === clearedGoalId) return null

  if (editing) {
    return (
      <div className={css.dock} data-goal-bar>
        <div className={`${css.bar} ${css.editBar}`}>
          <InlineEditor
            value={draft}
            label={t('objective.aria')}
            onChange={setDraft}
            onSave={() => { void handleEdit() }}
            onCancel={() => { setEditing(false) }}
          />
          {actionError !== null && <span className={css.error} role="alert">{actionError}</span>}
          <div className={css.actions}>
            <Tooltip portal label={t('action.save')} side="bottom" delayMs={500}>
              <button
                type="button"
                className={css.iconBtn}
                onClick={() => { void handleEdit() }}
                disabled={pending || draft.trim() === ''}
                aria-label={t('action.save')}
              >
                <IconCheckOutlineRegular size={14} />
              </button>
            </Tooltip>
            <Tooltip portal label={t('action.cancel')} side="bottom" delayMs={500}>
              <button
                type="button"
                className={css.iconBtn}
                onClick={() => { setEditing(false) }}
                disabled={pending}
                aria-label={t('action.cancel')}
              >
                <IconCloseOutlineRegular size={14} />
              </button>
            </Tooltip>
          </div>
        </div>
      </div>
    )
  }

  const title = goal.phase === 'blocked' ? goal.blockedReason?.message : undefined
  const label = goal.phase === 'active' ? activeLabel(activation, t) : t(PHASE_LABELS[goal.phase])
  const showResume = goal.phase === 'paused'
    || (goal.phase === 'active' && activation === 'disarmed')
  return (
    <div className={css.dock} data-goal-bar>
      <div className={css.bar} title={title ?? ''}>
        <span className={css.goalGlyph}><IconGoalOutlineRegular size={14} /></span>
        <span className={css.label}>{label}</span>
        <span className={css.objective}>{goal.objective}</span>
        {actionError !== null && <span className={css.error} role="alert">{actionError}</span>}
        <div className={css.actions}>
          {goal.phase === 'active' && activation === 'armed' && (
            <Tooltip portal label={t('action.pause')} side="bottom" delayMs={500}>
              <button type="button" className={css.iconBtn} disabled={pending} onClick={() => { void runAction(onPause) }} aria-label={t('action.pause')}>
                <IconPauseOutlineRegular size={14} />
              </button>
            </Tooltip>
          )}
          {showResume && (
            <Tooltip portal label={t('action.resume')} side="bottom" delayMs={500}>
              <button type="button" className={css.iconBtn} disabled={pending} onClick={() => { void runAction(onResume) }} aria-label={t('action.resume')}>
                <IconPlayOutlineRegular size={14} />
              </button>
            </Tooltip>
          )}
          <Tooltip portal label={t('action.edit')} side="bottom" delayMs={500}>
            <button
              type="button"
              className={css.iconBtn}
              disabled={pending}
              onClick={() => { setDraft(goal.objective); setEditing(true) }}
              aria-label={t('action.edit')}
            >
              <IconEditOutlineRegular size={14} />
            </button>
          </Tooltip>
          <Tooltip portal label={t('action.clear')} side="bottom" delayMs={500}>
            <button type="button" className={css.iconBtn} disabled={pending} onClick={() => { void handleClear(goal.id) }} aria-label={t('action.clear')}>
              <IconTrashOutlineRegular size={14} />
            </button>
          </Tooltip>
        </div>
      </div>
    </div>
  )
}

/** Read one interaction API call as the strip's settled outcome (the dsh
 * `RemoteResult` face rendered inline). */
export async function runGoalMutation(call: () => Promise<unknown>): Promise<GoalActionResult> {
  try {
    await call()
    return { ok: true }
  } catch (error) {
    const record = error as { code?: unknown, message?: unknown }
    return {
      ok: false,
      error: {
        code: typeof record.code === 'string' ? record.code : 'goal-mutation-failed',
        message: typeof record.message === 'string' ? record.message : String(error),
      },
    }
  }
}

/** Bind the strip's four mutations over the interaction API (the dsh
 * `GoalBarActions` injected face). */
export function goalActionsFor(
  interactions: InteractionApi,
  sessionId: string,
  goal: GoalViewValue,
  onGoalRefreshed: (goal: GoalViewValue | null) => void,
): GoalBarActions {
  const refOf = (): { id: string, revision: number } => ({ id: goal.id, revision: goal.revision })
  return {
    onEdit: (objective) => runGoalMutation(async () => {
      const reply = await interactions.goalsEdit({ agentId: sessionId, ref: refOf(), request: { objective } })
      onGoalRefreshed(reply.goal)
    }),
    onPause: () => runGoalMutation(async () => {
      const reply = await interactions.goalsPause({ agentId: sessionId, ref: refOf() })
      onGoalRefreshed(reply.goal)
    }),
    onResume: () => runGoalMutation(async () => {
      const reply = await interactions.goalsResume({ agentId: sessionId, ref: refOf() })
      onGoalRefreshed(reply.goal)
    }),
    onClear: () => runGoalMutation(async () => {
      await interactions.goalsClear({ agentId: sessionId, ref: refOf() })
      onGoalRefreshed(null)
    }),
  }
}