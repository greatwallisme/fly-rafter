/** The right dock's search-exclusion settings panel (dsh `SearchSettings.tsx`):
 * edits a draft rule list, saving the draft when the panel closes; the
 * `.gitignore` choice applies immediately. */

import { useId, useRef, useState } from 'react'
import type { JSX, RefObject } from 'react'
import {
  IconCloseOutlineRegular,
  IconPlusOutlineRegular,
  IconRefreshOutlineRegular,
  IconTrashOutlineRegular,
} from '../ui-primitives/icons/index.tsx'
import { filesText, filesZh } from './dock-labels.ts'
import {
  addRule,
  defaultRules,
  isDefaultRules,
  removeRule,
  setRuleEnabled,
  type ExclusionRule,
  type RuleInvalidReason,
} from './files-search.ts'

/** The settings panel's props: the navigator's draft rules and close face. */
export interface FilesSearchPanelProps {
  /** The draft rules the panel edits. */
  readonly rules: readonly ExclusionRule[]
  /** Whether the workspace's search leaves out entries `.gitignore` ignores. */
  readonly respectGitignore: boolean
  /** The control that opens and closes the panel; focus moving to it leaves the closing to its click. */
  readonly trigger: RefObject<HTMLElement | null>
  /** Replaces the draft without saving preferences. */
  readonly onChange: (rules: readonly ExclusionRule[]) => void
  /** Saves a new `.gitignore` choice at once. */
  readonly onRespectGitignore: (respectGitignore: boolean) => void
  /** Saves and closes the draft, returning focus to the trigger when requested. */
  readonly onClose: (refocus: boolean) => void
}

/** The settings panel. */
export function FilesSearchPanel({
  rules,
  respectGitignore,
  trigger,
  onChange,
  onRespectGitignore,
  onClose,
}: FilesSearchPanelProps): JSX.Element {
  const [text, setText] = useState('')
  const [invalid, setInvalid] = useState<RuleInvalidReason | undefined>(undefined)
  const add = useRef<HTMLInputElement | null>(null)
  const title = useId()
  const error = useId()
  // A control that is about to disappear hands the keyboard to the add field first, so the panel keeps it.
  const keepFocus = (): void => { add.current?.focus() }
  return (
    <section
      className="rdFilesSettings"
      role="dialog"
      aria-labelledby={title}
      tabIndex={-1}
      data-files-search-settings
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || event.nativeEvent.isComposing) return
        event.preventDefault()
        event.stopPropagation()
        onClose(true)
      }}
      onBlur={(event) => {
        const next = event.relatedTarget
        if (event.currentTarget.contains(next) || trigger.current?.contains(next) === true) return
        onClose(false)
      }}
    >
      <div className="rdFilesSettingsHeader">
        <span id={title} className="rdFilesSettingsTitle">{filesZh['settings.title']}</span>
        {!isDefaultRules(rules) && (
          <button
            type="button"
            className="rdFilesSearchTool"
            aria-label={filesZh['settings.restore']}
            title={filesZh['settings.restore']}
            data-files-settings-restore
            onClick={() => {
              keepFocus()
              onChange(defaultRules())
            }}
          >
            <IconRefreshOutlineRegular size={14} />
          </button>
        )}
        <button
          type="button"
          className="rdFilesSearchTool"
          aria-label={filesZh['settings.close']}
          title={filesZh['settings.close']}
          onClick={() => { onClose(true) }}
        >
          <IconCloseOutlineRegular size={14} />
        </button>
      </div>
      <p className="rdFilesSettingsDescription">{filesZh['settings.description']}</p>
      <div className="rdFilesRule rdFilesSettingsOption">
        <label className="rdFilesRuleLabel">
          <input
            type="checkbox"
            className="rdFilesRuleCheck"
            checked={respectGitignore}
            data-files-respect-gitignore
            onChange={(event) => { onRespectGitignore(event.target.checked) }}
          />
          <span className="rdFilesRuleName">{filesZh['settings.respectGitignore']}</span>
        </label>
      </div>
      <div className="rdFilesRule rdFilesAddRule">
        <IconPlusOutlineRegular size={14} className="rdFilesSearchToolArt" />
        <input
          ref={add}
          className="rdFilesRuleInput"
          type="text"
          value={text}
          placeholder={filesZh['settings.add']}
          aria-label={filesZh['settings.add']}
          aria-invalid={invalid !== undefined}
          aria-describedby={invalid === undefined ? undefined : error}
          autoComplete="off"
          spellCheck={false}
          autoFocus
          onChange={(event) => {
            setText(event.target.value)
            setInvalid(undefined)
          }}
          onKeyDown={(event) => {
            if (event.key !== 'Enter' || event.nativeEvent.isComposing) return
            event.preventDefault()
            const added = addRule(rules, text)
            if (added.kind === 'invalid') {
              setInvalid(added.reason)
              return
            }
            onChange(added.rules)
            setText('')
          }}
        />
      </div>
      {invalid !== undefined && (
        <p id={error} className="rdFilesSettingsError" role="alert">
          {filesZh[`settings.invalid.${invalid}`]}
        </p>
      )}
      <ul className="rdFilesRules">
        {rules.map(rule => (
          <li key={rule.path} className={rule.enabled ? 'rdFilesRule' : 'rdFilesRule rdFilesRuleOff'} data-files-rule={rule.path}>
            <label className="rdFilesRuleLabel">
              <input
                type="checkbox"
                className="rdFilesRuleCheck"
                checked={rule.enabled}
                aria-label={filesText(filesZh['settings.toggle'], { path: rule.path })}
                onChange={(event) => { onChange(setRuleEnabled(rules, rule.path, event.target.checked)) }}
              />
              <span className="rdFilesRuleName">{rule.path}</span>
            </label>
            <button
              type="button"
              className="rdFilesSearchTool"
              aria-label={filesText(filesZh['settings.remove'], { path: rule.path })}
              title={filesText(filesZh['settings.remove'], { path: rule.path })}
              onClick={() => {
                keepFocus()
                onChange(removeRule(rules, rule.path))
              }}
            >
              <IconTrashOutlineRegular size={14} />
            </button>
          </li>
        ))}
      </ul>
    </section>
  )
}
