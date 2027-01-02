/** The right dock's workspace search helpers (dsh `ui-sidebar-files`
 * `search-rules.ts`, `search-tree.ts`, and `search-preferences.ts` ported as
 * pure functions). The tree sends `workspaceFiles/search` with the enabled
 * exclusion rules, the hidden-entry choice and the `.gitignore` choice, and
 * draws the returned matches as a synthesized tree. */

/** One exclusion rule as the settings list shows and stores it. */
export interface ExclusionRule {
  /** Normalized name or `/`-separated workspace-relative path of a file or directory. */
  readonly path: string
  /** Whether the search leaves this path out now. */
  readonly enabled: boolean
}

/** Why a typed rule path was refused; each reason has its own `settings.invalid.*` line. */
export type RuleInvalidReason = 'empty' | 'nul' | 'absolute' | 'parent' | 'glob'

/** A typed rule path after normalization, or why it was refused. */
export type RulePathResult =
  | { readonly kind: 'ok', readonly path: string }
  | { readonly kind: 'invalid', readonly reason: RuleInvalidReason }

/** The search panel's persisted choices. */
export interface WorkspaceSearchPreferences {
  /** Exclusion rules, newest first. */
  readonly rules: readonly ExclusionRule[]
  /** Whether results include hidden entries. */
  readonly showHidden: boolean
  /** Whether the search leaves out entries the workspace's `.gitignore` files ignore. */
  readonly respectGitignore: boolean
}

/** One entry a search matched (the dsh `SearchMatch`). */
export interface SearchMatch {
  /** `/`-separated path relative to the workspace root, without leading or trailing `/`. */
  readonly path: string
  /** Whether the entry is a file, a directory, or something else. */
  readonly type: 'file' | 'directory' | 'other'
}

/** One synthesized result-tree level. */
export interface SearchTreeLevel {
  readonly entries: readonly { readonly name: string, readonly type: 'file' | 'directory' | 'other' }[]
  readonly truncated: boolean
}

/** The synthesized search-result tree (every ancestor listed and every level expanded). */
export interface SearchTreeState {
  readonly root: string
  readonly levels: Readonly<Record<string, SearchTreeLevel>>
  readonly expanded: readonly string[]
}

/**
 * Names excluded until the reader changes the list (dsh `DEFAULT_EXCLUDED_PATHS`),
 * in the order a restore lists them.
 */
const DEFAULT_EXCLUDED_PATHS: readonly string[] = [
  '.git', '.hg', '.next', '.pnpm-store', '.svn', '.turbo', '.yarn', 'build', 'coverage', 'dist', 'node_modules',
  '.DS_Store', '.Spotlight-V100', '.Trashes', '.fseventsd', 'Thumbs.db', 'desktop.ini', '$RECYCLE.BIN', 'System Volume Information',
]

/** Characters that would make a literal path read as a pattern. */
const GLOB = /[*?[\]{}!]/

/** The localStorage key the preferences of every workspace are stored under. */
export const SEARCH_PREFERENCES_KEY = 'dsh.sidebar-files.workspace-search.v1'

/** The minimal storage face the preference book reads and writes. */
export interface SearchStorage {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
}

/**
 * Normalize a typed rule path: trim it, turn `\` into `/`, merge repeated
 * `/`, and drop leading `./` and trailing `/`. Refuses an empty path, one
 * containing NUL, one that is absolute (leading `/`, a drive letter, `~`),
 * one with a `.` or `..` segment, and one containing a glob character.
 * @param input - the text the reader typed.
 * @returns the normalized path, or why it was refused.
 */
export function normalizeRulePath(input: string): RulePathResult {
  const slashed = input.trim().replace(/\\/g, '/')
  if (slashed === '') return { kind: 'invalid', reason: 'empty' }
  if (slashed.includes('\0')) return { kind: 'invalid', reason: 'nul' }
  const relative = slashed.replace(/\/{2,}/g, '/').replace(/^(?:\s|\.\/)+/, '')
  if (slashed.startsWith('/') || /^(?:\/|~|[A-Za-z]:)/.test(relative)) return { kind: 'invalid', reason: 'absolute' }
  const path = relative.replace(/^(.*[^\s/])?[\s/]*$/s, '$1')
  if (GLOB.test(path)) return { kind: 'invalid', reason: 'glob' }
  if (path === '') return { kind: 'invalid', reason: 'empty' }
  if (path.split('/').some(segment => segment === '.' || segment === '..')) return { kind: 'invalid', reason: 'parent' }
  return { kind: 'ok', path }
}

/**
 * The default rule list, every rule enabled.
 * @returns a new list in default order.
 */
export function defaultRules(): ExclusionRule[] {
  return DEFAULT_EXCLUDED_PATHS.map(path => ({ path, enabled: true }))
}

/**
 * The preferences before the reader changes anything.
 * @returns the default rules, hidden entries not shown, and `.gitignore` respected.
 */
export function defaultSearchPreferences(): WorkspaceSearchPreferences {
  return { rules: defaultRules(), showHidden: false, respectGitignore: true }
}

/**
 * Add a typed rule at the top of the list, enabled; an already-listed path is
 * enabled and moved to the top instead of being listed twice.
 * @param rules - the current list.
 * @param input - the text the reader typed.
 * @returns the new list, or why the text was refused.
 */
export function addRule(
  rules: readonly ExclusionRule[],
  input: string,
): { readonly kind: 'ok', readonly rules: readonly ExclusionRule[] } | { readonly kind: 'invalid', readonly reason: RuleInvalidReason } {
  const normalized = normalizeRulePath(input)
  if (normalized.kind === 'invalid') return normalized
  const { path } = normalized
  return { kind: 'ok', rules: [{ path, enabled: true }, ...rules.filter(rule => rule.path !== path)] }
}

/**
 * Remove one rule.
 * @param rules - the current list.
 * @param path - the rule's normalized path.
 * @returns the list without it.
 */
export function removeRule(rules: readonly ExclusionRule[], path: string): readonly ExclusionRule[] {
  return rules.filter(rule => rule.path !== path)
}

/**
 * Enable or disable one rule in place.
 * @param rules - the current list.
 * @param path - the rule's normalized path.
 * @param enabled - whether the search leaves the path out.
 * @returns the list with that rule changed.
 */
export function setRuleEnabled(rules: readonly ExclusionRule[], path: string, enabled: boolean): readonly ExclusionRule[] {
  return rules.map(rule => rule.path === path && rule.enabled !== enabled ? { path, enabled } : rule)
}

/**
 * The paths the search leaves out.
 * @param rules - the current list.
 * @returns the enabled rules' paths, in list order.
 */
export function enabledPaths(rules: readonly ExclusionRule[]): string[] {
  return rules.filter(rule => rule.enabled).map(rule => rule.path)
}

/**
 * Whether a rule list equals the default list: the same paths in the same
 * order, every rule enabled.
 * @param rules - the rule list.
 * @returns `true` when nothing differs from {@link defaultRules}.
 */
export function isDefaultRules(rules: readonly ExclusionRule[]): boolean {
  return rules.length === DEFAULT_EXCLUDED_PATHS.length
    && rules.every((rule, index) => rule.path === DEFAULT_EXCLUDED_PATHS[index] && rule.enabled)
}

/** The well-formed rules of a stored list, normalized, in stored order. */
function readRules(rules: readonly unknown[]): ExclusionRule[] {
  const parsed: ExclusionRule[] = []
  for (const rule of rules) {
    if (typeof rule !== 'object' || rule === null || !('path' in rule) || !('enabled' in rule)) continue
    const { path, enabled } = rule
    if (typeof path !== 'string' || typeof enabled !== 'boolean') continue
    const normalized = normalizeRulePath(path)
    if (normalized.kind === 'invalid' || parsed.some(kept => kept.path === normalized.path)) continue
    parsed.push({ path: normalized.path, enabled })
  }
  return parsed
}

/**
 * Read preferences back from a stored value, each field independent so a
 * missing or mistyped field takes the current default.
 * @param value - the parsed stored value.
 * @returns the preferences to use.
 */
export function readSearchPreferences(value: unknown): WorkspaceSearchPreferences {
  const defaults = defaultSearchPreferences()
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return defaults
  const field = (name: string): unknown => Object.hasOwn(value, name) ? Object.getOwnPropertyDescriptor(value, name)?.value : undefined
  const rules = field('rules')
  const showHidden = field('showHidden')
  const respectGitignore = field('respectGitignore')
  return {
    rules: Array.isArray(rules) ? readRules(rules) : defaults.rules,
    showHidden: typeof showHidden === 'boolean' ? showHidden : defaults.showHidden,
    respectGitignore: typeof respectGitignore === 'boolean' ? respectGitignore : defaults.respectGitignore,
  }
}

/**
 * The fields of preferences that differ from the defaults, as storage keeps
 * them: a field equal to its default is left out, so a later build's default
 * reaches it.
 * @param preferences - the preferences to store.
 * @returns the differing fields, or `undefined` when nothing differs.
 */
export function changedSearchPreferences(preferences: WorkspaceSearchPreferences): Partial<WorkspaceSearchPreferences> | undefined {
  const defaults = defaultSearchPreferences()
  const changed: { -readonly [K in keyof WorkspaceSearchPreferences]?: WorkspaceSearchPreferences[K] } = {}
  if (!isDefaultRules(preferences.rules)) changed.rules = preferences.rules.map(rule => ({ path: rule.path, enabled: rule.enabled }))
  if (preferences.showHidden !== defaults.showHidden) changed.showHidden = preferences.showHidden
  if (preferences.respectGitignore !== defaults.respectGitignore) changed.respectGitignore = preferences.respectGitignore
  return Object.keys(changed).length === 0 ? undefined : changed
}

/**
 * The storage key of one workspace root: the root as the Host reports it,
 * with trailing `/` and `\` removed except the one that makes a filesystem
 * root (`/`, `C:\`, `C:/`).
 * @param cwd - the Session's working directory.
 * @returns the key its preferences are stored under.
 */
export function searchWorkspaceKey(cwd: string): string {
  const trimmed = cwd.replace(/[/\\]+$/, '')
  if (trimmed === '') return cwd.slice(0, 1)
  if (/^[A-Za-z]:$/.test(trimmed) && cwd.length > trimmed.length) return cwd.slice(0, 3)
  return trimmed
}

/** The stored entries object (an unreadable or non-object value reads empty). */
function storedEntries(storage: SearchStorage | undefined, key: string): Record<string, unknown> {
  if (storage === undefined) return {}
  try {
    const raw = storage.getItem(key)
    if (raw === null) return {}
    const parsed: unknown = JSON.parse(raw)
    if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) return {}
    return parsed as Record<string, unknown>
  } catch {
    return {}
  }
}

/**
 * Read one workspace root's stored preferences (defaults when absent or
 * unreadable).
 * @param storage - the browser storage, or `undefined` outside a browser.
 * @param cwd - the Session's working directory.
 * @returns the preferences to use.
 */
export function loadSearchPreferences(storage: SearchStorage | undefined, cwd: string): WorkspaceSearchPreferences {
  const entries = storedEntries(storage, SEARCH_PREFERENCES_KEY)
  const key = searchWorkspaceKey(cwd)
  return Object.hasOwn(entries, key) ? readSearchPreferences(entries[key]) : defaultSearchPreferences()
}

/**
 * Persist one workspace root's preferences, keeping only fields that differ
 * from the defaults and removing the entry when nothing differs.
 * @param storage - the browser storage, or `undefined` outside a browser.
 * @param cwd - the Session's working directory.
 * @param preferences - the preferences to store.
 */
export function saveSearchPreferences(storage: SearchStorage | undefined, cwd: string, preferences: WorkspaceSearchPreferences): void {
  if (storage === undefined) return
  const entries = storedEntries(storage, SEARCH_PREFERENCES_KEY)
  const key = searchWorkspaceKey(cwd)
  const changed = changedSearchPreferences(preferences)
  if (changed === undefined) delete entries[key]
  else entries[key] = changed
  try {
    storage.setItem(SEARCH_PREFERENCES_KEY, JSON.stringify(entries))
  } catch {
    // A full or disabled storage keeps the in-memory preference.
  }
}

/** The empty-result hint keys (the dsh `sidebarFiles` `search.emptyHint.*` rows). */
export type SearchEmptyHintKey =
  | 'search.emptyHint.hidden'
  | 'search.emptyHint.excluded'
  | 'search.emptyHint.both'
  | 'search.emptyHint.ignored'
  | 'search.emptyHint.hiddenIgnored'
  | 'search.emptyHint.excludedIgnored'
  | 'search.emptyHint.all'

/**
 * Why an empty result may still hide matches: the filters the search applied.
 * @param filters - the hidden/excluded/ignored choices the search followed.
 * @returns the hint's key, or `undefined` when the search left nothing out.
 */
export function searchEmptyHint(filters: {
  readonly hiddenLeftOut: boolean
  readonly excluded: boolean
  readonly ignored: boolean
}): SearchEmptyHintKey | undefined {
  const { hiddenLeftOut: hidden, excluded, ignored } = filters
  if (hidden && excluded) return ignored ? 'search.emptyHint.all' : 'search.emptyHint.both'
  if (hidden) return ignored ? 'search.emptyHint.hiddenIgnored' : 'search.emptyHint.hidden'
  if (excluded) return ignored ? 'search.emptyHint.excludedIgnored' : 'search.emptyHint.excluded'
  return ignored ? 'search.emptyHint.ignored' : undefined
}

/** The absolute path of one child entry (never a doubled separator). */
function joinPath(parent: string, name: string): string {
  return parent.endsWith('/') ? `${parent}${name}` : `${parent}/${name}`
}

/**
 * Draw search results as a fully expanded tree: every directory the results
 * pass through gets a ready level (the root, each result's ancestors, and
 * each result that is itself a directory); a level lists the children the
 * results put there, once each, in first-seen order.
 * @param root - absolute path of the workspace root.
 * @param entries - the search's matches.
 * @returns the tree to draw.
 */
export function buildSearchTree(root: string, entries: readonly SearchMatch[]): SearchTreeState {
  type Names = Map<string, SearchMatch['type']>
  const children = new Map<string, Names>([[root, new Map()]])
  const directory = (path: string): Names => {
    const names = children.get(path) ?? new Map<string, SearchMatch['type']>()
    children.set(path, names)
    return names
  }
  for (const entry of entries) {
    const parts = entry.path.split('/')
    let parent = root
    for (const [index, name] of parts.entries()) {
      const type = index === parts.length - 1 ? entry.type : 'directory'
      const names = directory(parent)
      if (type === 'directory' || !names.has(name)) names.set(name, type)
      parent = joinPath(parent, name)
      if (type === 'directory') directory(parent)
    }
  }
  const levels: Record<string, SearchTreeLevel> = {}
  for (const [path, names] of children) {
    levels[path] = {
      entries: [...names].map(([name, type]) => ({ name, type })),
      truncated: false,
    }
  }
  return { root, levels, expanded: [...children.keys()] }
}

/**
 * Where the query occurs in one name, for highlighting (case-insensitive
 * simple folding; ranges index the name as given). An empty query has no
 * occurrence.
 * @param name - the drawn name.
 * @param query - the search text.
 * @returns non-overlapping `[start, end)` UTF-16 ranges, left to right.
 */
export function matchRanges(name: string, query: string): readonly (readonly [number, number])[] {
  if (query === '') return []
  const pattern = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu')
  return [...name.matchAll(pattern)].map(match => [match.index, match.index + match[0].length] as const)
}
