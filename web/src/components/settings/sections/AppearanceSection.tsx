/** The appearance section (W6-d): a browser-local preference, not a settings
 * namespace (fr composes no theme row; see `../theme.ts`).
 *
 * Every write goes to `localStorage` and is applied to the document
 * immediately, so the section never calls `settings.*` — the contract's
 * "外观节不写设置文档" scenario.
 */

import { useState, type JSX } from 'react'
import {
  applyAppearance,
  FONT_ROLES,
  FONT_SIZE_SPECS,
  readAppearance,
  resolvesDark,
  systemPrefersDark,
  THEME_PREFERENCES,
  writeAppearance,
  type AppearanceStorage,
  type AppearanceState,
  type FontRole,
  type ThemePreference,
} from '../../theme.ts'

/** The preference labels (zh, matching the page's language). */
const PREFERENCE_LABELS: Readonly<Record<ThemePreference, string>> = {
  light: '浅色',
  dark: '深色',
  system: '跟随系统',
}

/** The font role labels. */
const ROLE_LABELS: Readonly<Record<FontRole, string>> = {
  text: '正文字号',
  code: '代码字号',
  terminal: '终端字号',
}

/** The appearance section's presentation inputs. */
export interface AppearanceSectionProps {
  /** The storage face; defaults to `localStorage` (an in-memory stand-in when
   * the environment has none). */
  readonly storage?: AppearanceStorage
  /** The initial snapshot; defaults to the stored preference set. */
  readonly initial?: AppearanceState
}

/** Render the appearance preference row. */
export function AppearanceSection(props: AppearanceSectionProps): JSX.Element {
  const [state, setState] = useState<AppearanceState>(() => props.initial ?? readAppearance(props.storage))
  const commit = (next: AppearanceState): void => {
    const stored = writeAppearance(next, props.storage)
    setState(stored)
    applyAppearance(stored)
  }
  const setPreference = (preference: ThemePreference): void => {
    commit({ ...state, preference })
  }
  const setSize = (role: FontRole, text: string): void => {
    const parsed = Number(text.trim())
    commit({ ...state, fontSizes: { ...state.fontSizes, [role]: Number.isFinite(parsed) ? parsed : FONT_SIZE_SPECS[role].default } })
  }
  const systemDark = systemPrefersDark()
  return (
    <div className="settingsSection">
      <div className="settingsSectionHead">
        <h2 className="settingsSectionTitle">外观</h2>
        <p className="settingsSectionDesc">主题与字号保存在本浏览器；即时生效，不写入内核设置文档</p>
      </div>
      <div className="settingsFields">
        <div className="settingsField">
          <div className="settingsFieldHead">
            <span className="settingsFieldLabel">主题</span>
          </div>
          <div className="settingsCubes" role="group" aria-label="主题">
            {THEME_PREFERENCES.map(preference => {
              const selected = state.preference === preference
              const dark = resolvesDark(preference, systemDark)
              return (
                <button
                  key={preference}
                  type="button"
                  className={selected ? 'settingsCube settingsCubeSelected' : 'settingsCube'}
                  aria-pressed={selected}
                  data-dark={dark ? 'true' : 'false'}
                  onClick={() => {
                    setPreference(preference)
                  }}
                >
                  {PREFERENCE_LABELS[preference]}
                </button>
              )
            })}
          </div>
        </div>
        {FONT_ROLES.map((role) => {
          const spec = FONT_SIZE_SPECS[role]
          const value = state.fontSizes[role]
          return (
            <div className="settingsField" key={role}>
              <div className="settingsFieldHead">
                <label className="settingsFieldLabel" htmlFor={`settings-font-${role}`}>{ROLE_LABELS[role]}</label>
              </div>
              <input
                id={`settings-font-${role}`}
                className="settingsInput"
                type="text"
                inputMode="numeric"
                value={String(value)}
                onChange={(event) => {
                  setSize(role, event.target.value)
                }}
              />
              <p className="settingsHint">{spec.min} – {spec.max} px</p>
            </div>
          )
        })}
      </div>
    </div>
  )
}
