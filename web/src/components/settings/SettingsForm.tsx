/** One settings card's form frame (W6-d; the dsh
 * `ui-primitives/src/settings-form/SettingsForm.tsx` transcribed, plus the
 * user-decided restart-to-apply notice).
 *
 * The frame draws the read-only notice when the deployment stores settings
 * read-only, the card's controls, and the save that writes every staged edit.
 * Only a save writes. Leaving the page drops every staged edit, so the form
 * discards on unmount and offers no discard control.
 *
 * fr carries one addition the dsh frame has no need for: `settings.*` writes
 * land in the document and take effect on the next boot (PRD 19.2 条 48), so a
 * landed save states that plainly instead of implying a live reload.
 */

import { useEffect, useRef, type JSX, type ReactNode } from 'react'
import type { SettingsFormShell } from './form-model.ts'

/** The copy the frame renders. */
export interface SettingsFormLabels {
  /** Shown in place of the controls while the namespace is not served. */
  readonly unavailable: string
  /** Shown over the controls while the document is read-only. */
  readonly readOnly: string
  /** Shown beside the save after a save the host did not accept. */
  readonly saveFailed: string
  /** Shown after a landed save (the restart-to-apply fact). */
  readonly saved: string
  readonly save: string
  readonly saving: string
}

/** The default labels (zh; the dsh dictionary's copy verbatim where it
 * exists). */
export const DEFAULT_FORM_LABELS: SettingsFormLabels = {
  unavailable: '此设置在内核中不可用',
  readOnly: '设置文档当前只读；修改不会落盘',
  saveFailed: '保存未生效，请修正后重试',
  saved: '已保存，重启后生效',
  save: '保存',
  saving: '保存中…',
}

/** The frame's presentation inputs. */
export interface SettingsFormProps {
  readonly labels?: SettingsFormLabels
  readonly state: SettingsFormShell
  readonly onSave: () => void
  readonly onDiscard: () => void
  readonly children: ReactNode
}

/** Render one settings card's form. */
export function SettingsForm(props: SettingsFormProps): JSX.Element {
  const labels = props.labels ?? DEFAULT_FORM_LABELS
  const { state } = props
  const discard = useRef(props.onDiscard)
  discard.current = props.onDiscard
  // Leaving the page drops staged edits (the dsh frame's unmount discard).
  useEffect(() => () => {
    discard.current()
  }, [])
  if (!state.available) {
    return <p className="settingsUnavailable" role="status">{labels.unavailable}</p>
  }
  const blocked = !state.dirty || state.invalid || state.saving
  return (
    <div className="settingsForm">
      {state.writable ? null : <p className="settingsReadOnly" role="status">{labels.readOnly}</p>}
      {props.children}
      <div className="settingsFormFooter">
        {state.failed
          ? <p className="settingsSaveFailed" role="status">{state.failureMessage ?? labels.saveFailed}</p>
          : null}
        {state.saved && !state.failed ? <p className="settingsSaved" role="status">{labels.saved}</p> : null}
        <button type="button" className="settingsSave" disabled={blocked} onClick={props.onSave}>
          {state.saving ? labels.saving : labels.save}
        </button>
      </div>
    </div>
  )
}
