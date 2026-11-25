/** The composer plan chip (W3-c; dsh `PlanModeControl` + sample geometry).
 *
 * The chip renders only while the effective target is plan mode
 * (`pending ? !active : active` — a folded host value, not client optimism);
 * `undefined` (capability absent — no projection value has landed) renders
 * nothing. Exit executes `/plan off` through `commands.execute` (the dsh
 * `exitPlanMode` chain); a failure presents the error line, never a
 * fabricated flip.
 */

import { useEffect, useRef, useState, type JSX } from 'react'
import { ApiError, type InteractionApi } from '../api/index.ts'

/** The chip's presentation inputs. */
export interface PlanChipProps {
  /** The session's `plan` client-view value (`{active,pending}` or undefined). */
  readonly plan: { readonly active: boolean, readonly pending: boolean } | undefined
  /** The composer's lock (a pending prompt disables the exit). */
  readonly locked?: boolean
  readonly disabled?: boolean
  readonly onExitPlanMode: () => Promise<string | null>
}

/** The plan chip (`planChipWrap` face; sample index.html 614-622 verbatim). */
export function PlanChip(props: PlanChipProps): JSX.Element | null {
  const [leaving, setLeaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const aliveRef = useRef(true)

  useEffect(() => {
    aliveRef.current = true
    return () => {
      aliveRef.current = false
    }
  }, [])

  if (props.plan === undefined) return null
  const target = props.plan.pending ? !props.plan.active : props.plan.active
  if (!target) return null

  const off = (): void => {
    // No leaving/locked guard duplication: both disable the button, so no
    // click arrives on a disabled chip (the dsh comment verbatim).
    setLeaving(true)
    setError(null)
    void props.onExitPlanMode().then((failure) => {
      if (!aliveRef.current) return
      setLeaving(false)
      setError(failure)
    }, (reason: unknown) => {
      if (!aliveRef.current) return
      setLeaving(false)
      setError(reason instanceof Error ? reason.message : String(reason))
    })
  }

  return (
    <span className="planChipWrap">
      <button
        type="button"
        className="planChip"
        aria-label="计划模式已开启，点击退出"
        title="计划模式已开启 — 点击关闭（/plan off）"
        disabled={props.locked === true || props.disabled === true || leaving}
        onClick={off}
      >
        <span className="planChipGlyph" aria-hidden="true">
          <svg className="planRest" width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3"><path d="M3 2.5h8v9H3z" strokeLinejoin="round" /><path d="M5 5h4M5 7h4M5 9h2.5" strokeLinecap="round" /></svg>
          <svg className="planExit" width="14" height="14" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path fillRule="evenodd" clipRule="evenodd" d="M15 8A7 7 0 1 1 1 8A7 7 0 1 1 15 8ZM6.409 10.652L5.348 9.591L6.939 8L5.348 6.409L6.409 5.348L8 6.939L9.591 5.348L10.652 6.409L9.061 8L10.652 9.591L9.591 10.652L8 9.061Z" /></svg>
        </span>
        计划
      </button>
      {error !== null && <span className="planChipError" role="status" title={error}>{error}</span>}
    </span>
  )
}

/** Builds the exit face over the interaction API (the dsh `exitPlanMode`:
 * execute `/plan off`; a refused execution returns the failure line, an
 * unmatched command reports the unknown-command line, success answers
 * null. The fr adapter projects a matched execution to
 * `{commandId, result}` — the null answer is the unmatched arm). */
export function exitPlanModeFace(
  interactions: InteractionApi,
  sessionId: string,
): () => Promise<string | null> {
  return async (): Promise<string | null> => {
    try {
      const result = await interactions.commandsExecute({
        agentId: sessionId,
        line: '/plan off',
        submittedAttachments: [],
      })
      if (result === null || result === undefined) return 'unknown command: /plan off'
      return null
    } catch (error) {
      if (error instanceof ApiError) return `${error.message} (${error.code})`
      return error instanceof Error ? error.message : String(error)
    }
  }
}
