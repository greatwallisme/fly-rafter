/** The controls of a settings form (W6-d; the dsh
 * `ui-primitives/src/settings-form/fields.tsx` transcribed).
 *
 * Each control renders one field's label, its staged text, whether saving
 * would leave an override, and — when one stands — the reset that stages a
 * clear back to the composition layer. Nothing here writes: a control reports
 * what the user typed, and the form's save is the single point where a draft
 * becomes a document mutation.
 */

import { useState, type JSX, type ReactNode } from 'react'

/** What every settings field control needs regardless of its value type. */
export interface SettingsFieldProps {
  /** Stable id associating the label with its control. */
  readonly id: string
  readonly label: string
  /** Draft text this control renders. */
  readonly text: string
  /** True when saving would leave a user-layer entry for this field. */
  readonly overridden: boolean
  /** True when the draft is not a value this field accepts. */
  readonly invalid: boolean
  readonly overriddenLabel: string
  readonly resetLabel: string
  /** Copy shown in place of the hint while the draft is invalid. */
  readonly invalidLabel: string
  /** Disables every control (read-only document, or an unavailable namespace). */
  readonly disabled: boolean
  readonly onEdit: (text: string) => void
  readonly onReset: () => void
}

/** A staged value field. `numeric` only hints the keypad: which drafts a field
 * accepts is decided by its spec, so the control never silently rewrites what
 * the user typed. */
export function SettingsValueField(props: SettingsFieldProps & {
  readonly hint?: string
  /** Rules disclosed by the information button beside the label. */
  readonly help?: { readonly label: string, readonly content: ReactNode }
  readonly numeric?: boolean
  /** Render the draft in a multi-line textarea (JSON object/array fields). */
  readonly multiline?: boolean
  readonly placeholder?: string
}): JSX.Element {
  const helpId = `${props.id}-help`
  const messageId = `${props.id}-message`
  const hasMessage = props.invalid || Boolean(props.hint)
  const description = [hasMessage ? messageId : '', helpId].filter(Boolean).join(' ')
  return (
    <div className="settingsField">
      <div className="settingsFieldHead">
        <div className="settingsFieldLabelGroup">
          <label className="settingsFieldLabel" htmlFor={props.id}>{props.label}</label>
          {props.help !== undefined
            ? (
              <FieldHelp id={helpId} label={props.help.label} content={props.help.content} />
            )
            : null}
        </div>
        {props.overridden
          ? (
            <span className="settingsFieldBadges">
              <span className="settingsTag">{props.overriddenLabel}</span>
              <button
                type="button"
                className="settingsReset"
                disabled={props.disabled}
                onClick={props.onReset}
              >
                {props.resetLabel}
              </button>
            </span>
          )
          : null}
      </div>
      {props.multiline === true
        ? (
          <textarea
            id={props.id}
            className="settingsInput settingsTextarea"
            rows={6}
            spellCheck={false}
            {...props.invalid ? { 'aria-invalid': true } : {}}
            aria-describedby={description === '' ? undefined : description}
            value={props.text}
            placeholder={props.placeholder ?? ''}
            disabled={props.disabled}
            onChange={(event) => {
              props.onEdit(event.target.value)
            }}
          />
        )
        : (
          <input
            id={props.id}
            className="settingsInput"
            type="text"
            {...props.numeric === true ? { inputMode: 'numeric' as const } : {}}
            {...props.invalid ? { 'aria-invalid': true } : {}}
            aria-describedby={description === '' ? undefined : description}
            value={props.text}
            placeholder={props.placeholder ?? ''}
            disabled={props.disabled}
            onChange={(event) => {
              props.onEdit(event.target.value)
            }}
          />
        )}
      {hasMessage
        ? (
          <p id={messageId} className={props.invalid ? 'settingsInvalid' : 'settingsHint'}>
            {props.invalid ? props.invalidLabel : props.hint}
          </p>
        )
        : null}
    </div>
  )
}

/** The optional disclosure beside a field label (its own component so the
 * expanded state stays local). */
function FieldHelp(props: { readonly id: string, readonly label: string, readonly content: ReactNode }): JSX.Element {
  const [open, setOpen] = useState(false)
  return (
    <>
      <button
        type="button"
        className="settingsHelpButton"
        aria-label={props.label}
        aria-expanded={open}
        aria-controls={props.id}
        onClick={() => {
          setOpen(!open)
        }}
      >
        ?
      </button>
      {open
        ? (
          <div id={props.id} className="settingsHelp" role="region" aria-label={props.label}>
            {props.content}
          </div>
        )
        : null}
    </>
  )
}

/** A write-only credential control: one compact key row (the dsh
 * `ApiKeyInput` inside `ProviderEditor`'s key field).
 *
 * The value never rides a response, so the control reports only whether one is
 * configured and starts blank; a blank draft writes nothing, which keeps the
 * stored key rather than clearing it. The visible label is the field's own
 * name ("API 密钥"); the environment reference rides the placeholder and the
 * help disclosure instead, so the title row never repeats the env name. An
 * entered draft reveals through the trailing eye toggle (the dsh `keyToggle`).
 */
export function SettingsSecretField(props: Pick<SettingsFieldProps, 'id' | 'label' | 'text' | 'disabled' | 'onEdit'> & {
  readonly hint: string
  /** Hint text shown while the draft is empty (the env fallback copy). */
  readonly placeholder: string
  /** Help disclosure copy beside the label (the credential fallback order). */
  readonly help?: string
  /** Whether the host reports a configured credential for this reference. */
  readonly configured: boolean
  /** The stored-file source the dsh copy keys its "saved" wording on (an
   * env-only credential is configured but reads as a fallback, not saved). */
  readonly savedCredential: boolean
  readonly stateLabel: string
}): JSX.Element {
  const [revealedValue, setRevealedValue] = useState<string | undefined>()
  // A changed draft starts masked: the reveal stores the exact value it
  // revealed, so any edit (including a cleared-and-retyped one) drops it
  // (the dsh `ApiKeyInput` `revealedValue === value`).
  const revealed = props.text.length > 0 && revealedValue === props.text
  const helpId = `${props.id}-help`
  const [helpOpen, setHelpOpen] = useState(false)
  return (
    <div className="settingsField settingsSecretField">
      <div className="settingsFieldHead">
        <div className="settingsFieldLabelGroup">
          <label className="settingsFieldLabel settingsKeyLabel" htmlFor={props.id}>{props.label}</label>
          {props.help === undefined
            ? null
            : (
              <button
                type="button"
                className="settingsHelpButton"
                aria-label="认证详情"
                aria-expanded={helpOpen}
                aria-controls={helpId}
                onClick={() => {
                  setHelpOpen(!helpOpen)
                }}
              >
                ?
              </button>
            )}
        </div>
        <span className="settingsFieldBadges">
          <span className={props.configured ? 'settingsTag' : 'settingsTagQuiet'}>{props.stateLabel}</span>
        </span>
      </div>
      <div className="settingsKeyInput">
        <input
          id={props.id}
          className={props.text.length > 0 ? 'settingsInput settingsKeyInputFilled' : 'settingsInput'}
          type={revealed ? 'text' : 'password'}
          autoComplete="new-password"
          aria-describedby={`${props.id}-hint`}
          value={props.text}
          placeholder={props.placeholder}
          disabled={props.disabled}
          onChange={(event) => {
            setRevealedValue(undefined)
            props.onEdit(event.target.value)
          }}
        />
        {props.text.length === 0
          ? null
          : (
            <button
              type="button"
              className="settingsKeyToggle"
              aria-label={revealed ? '隐藏密钥' : '显示密钥'}
              aria-pressed={revealed}
              disabled={props.disabled}
              onClick={() => {
                setRevealedValue(revealed ? undefined : props.text)
              }}
            >
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" aria-hidden="true">
                <path d="M1.5 8C2.9 5.25 5.25 3.5 8 3.5C10.75 3.5 13.1 5.25 14.5 8C13.1 10.75 10.75 12.5 8 12.5C5.25 12.5 2.9 10.75 1.5 8Z" />
                <path d="M10 8C10 9.1 9.1 10 8 10C6.9 10 6 9.1 6 8C6 6.9 6.9 6 8 6C9.1 6 10 6.9 10 8Z" />
                {revealed ? <path d="M2.5 2.5L13.5 13.5" /> : null}
              </svg>
            </button>
          )}
      </div>
      {helpOpen && props.help !== undefined
        ? <div id={helpId} className="settingsHelp" role="region" aria-label="认证详情">{props.help}</div>
        : null}
      <p id={`${props.id}-hint`} className="settingsHint">{props.hint}</p>
    </div>
  )
}

/** A staged switch over a boolean field (the dsh `Switch`; the staged form
 * model keeps the draft until save). */
export function SettingsSwitchField(props: Pick<SettingsFieldProps, 'id' | 'label' | 'overridden' | 'overriddenLabel' | 'resetLabel' | 'disabled' | 'onReset'> & {
  readonly checked: boolean
  /** Stage the opposite of the shown value. */
  readonly onToggle: (next: boolean) => void
}): JSX.Element {
  return (
    <div className="settingsField settingsSwitchRow">
      <div className="settingsFieldHead">
        <label className="settingsFieldLabel" htmlFor={props.id}>{props.label}</label>
        {props.overridden
          ? (
            <span className="settingsFieldBadges">
              <span className="settingsTag">{props.overriddenLabel}</span>
              <button type="button" className="settingsReset" disabled={props.disabled} onClick={props.onReset}>
                {props.resetLabel}
              </button>
            </span>
          )
          : null}
      </div>
      <label className="settingsSwitch" htmlFor={props.id}>
        <input
          id={props.id}
          type="checkbox"
          checked={props.checked}
          disabled={props.disabled}
          onChange={(event) => {
            props.onToggle(event.target.checked)
          }}
        />
        <span className="settingsSwitchThumb" />
      </label>
    </div>
  )
}

/** A staged choice over a string enum: renders one radio-cube row (the dsh
 * theme-cube shape, reused for every enum field). */
export function SettingsChoiceField(props: Pick<SettingsFieldProps, 'id' | 'label' | 'overridden' | 'overriddenLabel' | 'resetLabel' | 'disabled' | 'onReset'> & {
  readonly choices: readonly string[]
  readonly selected: string
  readonly onSelect: (choice: string) => void
}): JSX.Element {
  return (
    <div className="settingsField">
      <div className="settingsFieldHead">
        <span className="settingsFieldLabel">{props.label}</span>
        {props.overridden
          ? (
            <span className="settingsFieldBadges">
              <span className="settingsTag">{props.overriddenLabel}</span>
              <button type="button" className="settingsReset" disabled={props.disabled} onClick={props.onReset}>
                {props.resetLabel}
              </button>
            </span>
          )
          : null}
      </div>
      <div className="settingsCubes" role="group" aria-label={props.label}>
        {props.choices.map(choice => (
          <button
            key={choice}
            type="button"
            className={choice === props.selected ? 'settingsCube settingsCubeSelected' : 'settingsCube'}
            aria-pressed={choice === props.selected}
            disabled={props.disabled}
            onClick={() => {
              props.onSelect(choice)
            }}
          >
            {choice}
          </button>
        ))}
      </div>
    </div>
  )
}
