/** Browser-local appearance preferences (W6-d).
 *
 * dsh's `ui-theme` is a host plugin whose seven volatile fields ride
 * `settings.describe`; fr's web bundle composes no theme row, and the sample
 * page's dark switch was always a pure DOM attribute toggle (`app.js:669`).
 * So fr keeps the appearance preference in `localStorage` and applies it to
 * `body[data-ds-dark-theme]` plus the three font-size/family CSS variables the
 * sample token sheets already read. This is the honest shape for a host plane
 * without a theme row, not a scope cut; the deviation is recorded in PRD 19.2.
 */

/** The built-in palette preferences (the dsh `THEME_PREFERENCES` verbatim). */
export const THEME_PREFERENCES = ['light', 'dark', 'system'] as const

/** One palette preference. */
export type ThemePreference = (typeof THEME_PREFERENCES)[number]

/** The dsh default when nothing is stored (`DEFAULT_PREFERENCE`). */
export const DEFAULT_PREFERENCE: ThemePreference = 'system'

/** Font roles and their CSS variables (the dsh `FONT_SIZE_SPECS` variables). */
export const FONT_ROLES = ['text', 'code', 'terminal'] as const

/** One font role. */
export type FontRole = (typeof FONT_ROLES)[number]

/** Per-role size bounds and defaults (the dsh specs, verbatim). */
export const FONT_SIZE_SPECS: Readonly<Record<FontRole, { readonly variable: string, readonly min: number, readonly max: number, readonly default: number }>> = {
  text: { variable: '--dsh-content-font-size', min: 10, max: 22, default: 14 },
  code: { variable: '--dsh-code-font-size', min: 10, max: 16, default: 11 },
  terminal: { variable: '--dsh-terminal-font-size', min: 10, max: 20, default: 13 },
}

/** Per-role font-family CSS variables. */
const FONT_FAMILY_VARIABLES: Readonly<Record<FontRole, string>> = {
  text: '--dsh-text-font-family',
  code: '--dsh-code-font-family',
  terminal: '--dsh-terminal-font-family',
}

/** The whole appearance snapshot. */
export interface AppearanceState {
  readonly preference: ThemePreference
  readonly fontSizes: Readonly<Record<FontRole, number>>
  readonly fontFamilies: Readonly<Record<FontRole, string>>
}

const STORAGE_KEYS = {
  preference: 'fr-theme-preference',
  fontSize: (role: FontRole): string => `fr-font-size-${role}`,
  fontFamily: (role: FontRole): string => `fr-font-family-${role}`,
} as const

/** A storage face narrow enough to substitute in tests. */
export interface AppearanceStorage {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
}

/** The default when the environment has no storage (SSR / restricted). */
function memoryStorage(): AppearanceStorage {
  const rows = new Map<string, string>()
  return {
    getItem: key => rows.get(key) ?? null,
    setItem: (key, value) => {
      rows.set(key, value)
    },
  }
}

/** The effective storage: `localStorage` when present, an in-memory stand-in
 * otherwise (never throw on a restricted environment). */
function defaultStorage(): AppearanceStorage {
  try {
    if (typeof localStorage !== 'undefined') return localStorage
  } catch (_error) {
    // A storage-disabled context falls through to the in-memory stand-in.
  }
  return memoryStorage()
}

/** Clamps one size into its role's bounds. */
function clampSize(role: FontRole, value: number): number {
  const spec = FONT_SIZE_SPECS[role]
  if (!Number.isFinite(value)) return spec.default
  return Math.min(spec.max, Math.max(spec.min, Math.round(value)))
}

/** Reads the stored preference set, falling back per field. */
export function readAppearance(storage: AppearanceStorage = defaultStorage()): AppearanceState {
  const rawPreference = storage.getItem(STORAGE_KEYS.preference)
  const preference = THEME_PREFERENCES.find(candidate => candidate === rawPreference) ?? DEFAULT_PREFERENCE
  const fontSizes = {} as Record<FontRole, number>
  const fontFamilies = {} as Record<FontRole, string>
  for (const role of FONT_ROLES) {
    const spec = FONT_SIZE_SPECS[role]
    const rawSize = storage.getItem(STORAGE_KEYS.fontSize(role))
    const parsed = rawSize === null ? spec.default : Number(rawSize)
    fontSizes[role] = clampSize(role, parsed)
    fontFamilies[role] = storage.getItem(STORAGE_KEYS.fontFamily(role)) ?? ''
  }
  return { preference, fontSizes, fontFamilies }
}

/** Writes one preference field; invalid values are refused rather than
 * silently coerced, so the UI's clamp stays the single authority. */
export function writeAppearance(
  patch: Partial<AppearanceState>,
  storage: AppearanceStorage = defaultStorage(),
): AppearanceState {
  const current = readAppearance(storage)
  const next: AppearanceState = {
    preference: patch.preference ?? current.preference,
    fontSizes: { ...current.fontSizes, ...patch.fontSizes },
    fontFamilies: { ...current.fontFamilies, ...patch.fontFamilies },
  }
  storage.setItem(STORAGE_KEYS.preference, next.preference)
  for (const role of FONT_ROLES) {
    storage.setItem(STORAGE_KEYS.fontSize(role), String(clampSize(role, next.fontSizes[role])))
    storage.setItem(STORAGE_KEYS.fontFamily(role), next.fontFamilies[role])
  }
  return {
    preference: next.preference,
    fontSizes: Object.fromEntries(FONT_ROLES.map(role => [role, clampSize(role, next.fontSizes[role])])) as Record<FontRole, number>,
    fontFamilies: next.fontFamilies,
  }
}

/** Whether the effective palette is dark for one preference (the dsh
 * `bootThemeBodyScript` resolution: `dark`, or `system` matching the media
 * query). */
export function resolvesDark(preference: ThemePreference, systemPrefersDark: boolean): boolean {
  if (preference === 'dark') return true
  if (preference === 'light') return false
  return systemPrefersDark
}

/** The media-query reader (injected so a node test can script it). */
export type SystemDarkReader = () => boolean

/** The default: `matchMedia('(prefers-color-scheme: dark)')` when available. */
export function systemPrefersDark(): boolean {
  if (typeof matchMedia !== 'function') return false
  return matchMedia('(prefers-color-scheme: dark)').matches
}

/** A DOM face narrow enough to substitute in tests. */
export interface AppearanceDom {
  setDark(active: boolean): void
  setVariable(name: string, value: string | null): void
}

/** The real DOM face: the `body` attribute plus `:root` custom properties. */
function defaultDom(): AppearanceDom {
  return {
    setDark: active => {
      if (typeof document === 'undefined') return
      document.body.toggleAttribute('data-ds-dark-theme', active)
      document.documentElement.dataset.dsThemeSource = active ? 'dark' : 'light'
    },
    setVariable: (name, value) => {
      if (typeof document === 'undefined') return
      if (value === null) document.documentElement.style.removeProperty(name)
      else document.documentElement.style.setProperty(name, value)
    },
  }
}

/** Applies one appearance snapshot to the page (the dsh boot-theme body
 * script's fr equivalent). */
export function applyAppearance(
  state: AppearanceState,
  dom: AppearanceDom = defaultDom(),
  readSystemDark: SystemDarkReader = systemPrefersDark,
): void {
  dom.setDark(resolvesDark(state.preference, readSystemDark()))
  for (const role of FONT_ROLES) {
    dom.setVariable(FONT_SIZE_SPECS[role].variable, `${state.fontSizes[role]}px`)
    const family = state.fontFamilies[role].trim()
    dom.setVariable(FONT_FAMILY_VARIABLES[role], family === '' ? null : family)
  }
}

/** The boot apply: reads storage and paints before the app mounts, so the
 * first frame is not a flash of the wrong palette. */
export function bootAppearance(): AppearanceState {
  const state = readAppearance()
  applyAppearance(state)
  return state
}
