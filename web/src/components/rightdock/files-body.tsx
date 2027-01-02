/** The right dock's file tree (dsh `ui-sidebar-files`: the session's workspace
 * root listed one level at a time, directories first then by natural name
 * order). Every level keys by absolute path and asks the workspace-file face
 * for exactly that level; a file row asks the dock's owner to open it (a
 * `file:` document tab claims it). The header's search toggle opens the
 * workspace search bar (dsh `ui-sidebar-files` search): a query searches the
 * whole workspace through `workspaceFiles/search` with the enabled exclusion
 * rules, the hidden-entry choice and the `.gitignore` choice, and the matches
 * draw as a synthesized expanded tree with the matched text highlighted.
 */

import { useCallback, useEffect, useRef, useState } from 'react'
import type { JSX, ReactNode } from 'react'
import {
  FileTypeIcon,
} from '../ui-primitives/FileTypeIcon.tsx'
import {
  IconCloseOutlineRegular,
  IconFolderOpenRegular,
  IconFolderCloseRegular,
  IconInfoOutlineRegular,
  IconRefreshOutlineRegular,
  IconSearchOutlineRegular,
} from '../ui-primitives/icons/index.tsx'
import { workspaceFileList, workspaceFileSearch } from '../../api/workspace.ts'
import type { WorkspaceDirectoryEntry } from '../../api/workspace.ts'
import type { RpcCaller } from '../../transport/rpc.ts'
import { filesText, filesZh } from './dock-labels.ts'
import { FilesSearchPanel } from './files-search-panel.tsx'
import {
  buildSearchTree,
  enabledPaths,
  loadSearchPreferences,
  matchRanges,
  saveSearchPreferences,
  searchEmptyHint,
  type ExclusionRule,
  type SearchStorage,
  type SearchTreeState,
  type WorkspaceSearchPreferences,
} from './files-search.ts'

/** Natural, case-insensitive name order so `file2` precedes `file10`. */
const byName = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })

/** Directories first, then everything else, each group by name. */
export function orderEntries(entries: readonly WorkspaceDirectoryEntry[]): WorkspaceDirectoryEntry[] {
  return [...entries].sort((left, right) => {
    const group = Number(right.type === 'directory') - Number(left.type === 'directory')
    return group !== 0 ? group : byName.compare(left.name, right.name)
  })
}

/** Join a parent directory with one child name (never a doubled separator). */
export function childPath(parent: string, name: string): string {
  return parent.endsWith('/') ? `${parent}${name}` : `${parent}/${name}`
}

/** One directory level's read state. */
type LevelState =
  | { readonly kind: 'loading' }
  | { readonly kind: 'ready', readonly entries: readonly WorkspaceDirectoryEntry[], readonly truncated: boolean }
  | { readonly kind: 'failed', readonly message: string }

/** One settled workspace search, as the body draws it instead of the tree. */
type SearchOutcome =
  | {
    readonly kind: 'found'
    readonly query: string
    readonly tree: SearchTreeState
    readonly count: number
    readonly truncated: boolean
    readonly incomplete: boolean
    readonly hiddenLeftOut: boolean
    readonly excluded: boolean
    readonly ignored: boolean
  }
  | {
    readonly kind: 'failed'
    readonly query: string
    readonly message: string
  }

/** The pane's search while its query is not blank. */
interface SearchState {
  readonly pending: boolean
  readonly result: SearchOutcome | undefined
}

/** The browser storage (absent outside a browser, where preferences stay in memory). */
function browserStorage(): SearchStorage | undefined {
  if (typeof localStorage === 'undefined') return undefined
  return localStorage
}

/** Whether two rule lists hold the same rules in the same order. */
function sameRules(left: readonly ExclusionRule[], right: readonly ExclusionRule[]): boolean {
  return left.length === right.length
    && left.every((rule, index) => rule.path === right[index]?.path && rule.enabled === right[index]?.enabled)
}

/** The simple eye/eye-off glyphs the show-hidden toggle draws. */
function EyeIcon({ off }: { off: boolean }): JSX.Element {
  return (
    <svg width="15" height="15" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path
        d="M1.6 8s2.4-4.2 6.4-4.2S14.4 8 14.4 8s-2.4 4.2-6.4 4.2S1.6 8 1.6 8Z"
        stroke="currentColor"
        strokeWidth="1"
        strokeLinejoin="round"
      />
      <circle cx="8" cy="8" r="1.9" stroke="currentColor" strokeWidth="1" />
      {off ? <path d="M2.5 2.5l11 11" stroke="currentColor" strokeWidth="1" strokeLinecap="round" /> : null}
    </svg>
  )
}

/** One entry's name with the occurrences of the query highlighted. */
function HighlightedName({ name, query }: { name: string, query: string }): JSX.Element {
  const ranges = matchRanges(name, query)
  if (ranges.length === 0) return <span className="rdFilesName">{name}</span>
  const parts: ReactNode[] = []
  let at = 0
  for (const [start, end] of ranges) {
    if (start > at) parts.push(name.slice(at, start))
    parts.push(<mark key={start} className="rdFilesMatch">{name.slice(start, end)}</mark>)
    at = end
  }
  if (at < name.length) parts.push(name.slice(at))
  return <span className="rdFilesName">{parts}</span>
}

/** The files tab's props: the rpc face, the session whose workspace it shows,
 * and the open-a-file intent. */
export interface FilesBodyProps {
  readonly rpc: RpcCaller
  readonly sessionId: string
  /** Absolute root; the session's cwd. */
  readonly root: string
  readonly onOpen: (path: string) => void
}

/** The file tree body. */
export function FilesBody({ rpc, sessionId, root, onOpen }: FilesBodyProps): JSX.Element {
  const [levels, setLevels] = useState<Record<string, LevelState>>({})
  const [expanded, setExpanded] = useState<readonly string[]>([root])
  // One listing in force per level: asking again retires the in-flight read.
  const inFlight = useRef<Map<string, number>>(new Map())

  // ---- search state -------------------------------------------------------
  const scopeKey = `${sessionId}\u0000${root}`
  const [lastScope, setLastScope] = useState(scopeKey)
  const [searchBarOpen, setSearchBarOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [preferences, setPreferences] = useState<WorkspaceSearchPreferences>(
    () => loadSearchPreferences(browserStorage(), root),
  )
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [draftRules, setDraftRules] = useState<readonly ExclusionRule[] | undefined>(undefined)
  const [search, setSearch] = useState<SearchState | undefined>(undefined)
  const [searchExpanded, setSearchExpanded] = useState<readonly string[]>([])
  const [retryToken, setRetryToken] = useState(0)
  const settingsTrigger = useRef<HTMLButtonElement | null>(null)
  const searchInput = useRef<HTMLInputElement | null>(null)

  // A session/root switch resets the pane's search and preferences (the
  // render-phase adjustment React documents for derived resets).
  if (lastScope !== scopeKey) {
    setLastScope(scopeKey)
    setSearchBarOpen(false)
    setQuery('')
    setPreferences(loadSearchPreferences(browserStorage(), root))
    setSettingsOpen(false)
    setDraftRules(undefined)
    setSearch(undefined)
    setSearchExpanded([])
  }

  const load = useCallback((path: string): void => {
    const ticket = (inFlight.current.get(path) ?? 0) + 1
    inFlight.current.set(path, ticket)
    setLevels((current) => ({ ...current, [path]: { kind: 'loading' } }))
    void workspaceFileList(rpc, sessionId, path).then(
      (listing) => {
        if (inFlight.current.get(path) !== ticket) return
        setLevels((current) => ({
          ...current,
          [path]: { kind: 'ready', entries: orderEntries(listing.entries), truncated: listing.truncated },
        }))
      },
      (error: unknown) => {
        if (inFlight.current.get(path) !== ticket) return
        const message = error instanceof Error ? error.message : String(error)
        setLevels((current) => ({ ...current, [path]: { kind: 'failed', message } }))
      },
    )
  }, [rpc, sessionId])

  // Load the root once per (session, root) change.
  useEffect(() => {
    inFlight.current = new Map()
    setLevels({})
    setExpanded([root])
    load(root)
  }, [root, load])

  // Focus the search field when the bar opens.
  useEffect(() => {
    if (searchBarOpen) searchInput.current?.focus()
  }, [searchBarOpen])

  const trimmedQuery = query.trim()

  // Run the workspace search on every query or preference change; a newer
  // search (or unmount) aborts the previous one, and the transport announces
  // the abort so the Host terminates its ripgrep process.
  useEffect(() => {
    if (trimmedQuery === '') {
      setSearch(undefined)
      return
    }
    const controller = new AbortController()
    setSearch((current) => ({
      pending: true,
      result: current?.result?.kind === 'failed' ? undefined : current?.result,
    }))
    const rules = enabledPaths(preferences.rules)
    const request = {
      query: trimmedQuery,
      excludedPaths: rules,
      includeHidden: preferences.showHidden,
      respectGitignore: preferences.respectGitignore,
    }
    void workspaceFileSearch(rpc, sessionId, { path: root }, request, controller.signal).then(
      (answer) => {
        if (controller.signal.aborted) return
        const tree = buildSearchTree(root, answer.matches)
        setSearchExpanded(tree.expanded)
        setSearch({
          pending: false,
          result: {
            kind: 'found',
            query: trimmedQuery,
            tree,
            count: answer.matches.length,
            truncated: answer.truncated,
            incomplete: answer.incomplete,
            hiddenLeftOut: !preferences.showHidden,
            excluded: rules.length > 0,
            ignored: preferences.respectGitignore,
          },
        })
      },
      (error: unknown) => {
        if (controller.signal.aborted) return
        setSearch({
          pending: false,
          result: {
            kind: 'failed',
            query: trimmedQuery,
            message: error instanceof Error ? error.message : String(error),
          },
        })
      },
    )
    return () => { controller.abort() }
  }, [rpc, sessionId, root, trimmedQuery, preferences, retryToken])

  const updatePreferences = useCallback((patch: Partial<WorkspaceSearchPreferences>): void => {
    setPreferences((current) => {
      const next = { ...current, ...patch }
      saveSearchPreferences(browserStorage(), root, next)
      return next
    })
  }, [root])

  const closeSettings = useCallback((rules: readonly ExclusionRule[], refocus: boolean): void => {
    setSettingsOpen(false)
    setDraftRules(undefined)
    if (refocus) settingsTrigger.current?.focus()
    if (!sameRules(rules, preferences.rules)) updatePreferences({ rules })
  }, [preferences.rules, updatePreferences])

  const toggle = useCallback((path: string): void => {
    // Collapse, or expand (loading the level once). The fetch stays outside the
    // state updater: calling it inside one runs it twice under StrictMode and
    // violates updater purity.
    if (expanded.includes(path)) {
      setExpanded(expanded.filter((value) => value !== path))
      return
    }
    const level = levels[path]
    if (level === undefined || level.kind !== 'ready') load(path)
    setExpanded([...expanded, path])
  }, [expanded, levels, load])

  const toggleSearchDirectory = useCallback((path: string): void => {
    setSearchExpanded((current) => (
      current.includes(path) ? current.filter((value) => value !== path) : [...current, path]
    ))
  }, [])

  /** Render one directory level's children, with nested expanded subtrees. */
  const renderLevel = (path: string): ReactNode => {
    const level = levels[path]
    if (level === undefined || level.kind === 'loading') {
      return <li className="rdFilesStatus" data-files-status="loading">…</li>
    }
    if (level.kind === 'failed') {
      return <li className="rdFilesError" data-files-status="failed">{level.message}</li>
    }
    if (level.entries.length === 0) {
      return <li className="rdFilesEmpty" data-files-status="empty">{filesZh.empty}</li>
    }
    return (
      <>
        {level.entries.map((entry) => {
          const entryPath = childPath(path, entry.name)
          if (entry.type === 'directory') {
            const open = expanded.includes(entryPath)
            return (
              <li key={entryPath} className="rdFilesGroup" data-files-entry="directory" data-files-path={entryPath}>
                <button
                  type="button"
                  className="rdFilesRow"
                  aria-expanded={open}
                  onClick={() => { toggle(entryPath) }}
                >
                  {open
                    ? <IconFolderOpenRegular size={16} className="rdFilesIcon" />
                    : <IconFolderCloseRegular size={16} className="rdFilesIcon" />}
                  <span className="rdFilesName">{entry.name}</span>
                </button>
                {open ? <ul className="rdFilesList">{renderLevel(entryPath)}</ul> : null}
              </li>
            )
          }
          if (entry.type === 'file') {
            return (
              <li key={entryPath} className="rdFilesGroup" data-files-entry="file" data-files-path={entryPath}>
                <button
                  type="button"
                  className="rdFilesRow"
                  onClick={() => { onOpen(entryPath) }}
                >
                  <FileTypeIcon path={entry.name} size={16} className="rdFilesIcon" />
                  <span className="rdFilesName">{entry.name}</span>
                </button>
              </li>
            )
          }
          // `other` (a symlink, socket, device): shown, not openable.
          return (
            <li key={entryPath} className="rdFilesGroup" data-files-entry="other" data-files-path={entryPath}>
              <span className="rdFilesRow rdFilesName">{entry.name}</span>
            </li>
          )
        })}
        {level.truncated
          ? <li className="rdFilesTruncated">{filesZh.truncated}</li>
          : null}
      </>
    )
  }

  /** Render one level of the synthesized search result tree. */
  const renderSearchLevel = (tree: SearchTreeState, path: string, highlight: string): ReactNode => {
    const level = tree.levels[path]
    if (level === undefined || level.entries.length === 0) return null
    return (
      <>
        {level.entries.map((entry) => {
          const entryPath = childPath(path, entry.name)
          if (entry.type === 'directory') {
            const open = searchExpanded.includes(entryPath)
            return (
              <li key={entryPath} className="rdFilesGroup" data-files-entry="directory" data-files-path={entryPath}>
                <button
                  type="button"
                  className="rdFilesRow"
                  aria-expanded={open}
                  onClick={() => { toggleSearchDirectory(entryPath) }}
                >
                  {open
                    ? <IconFolderOpenRegular size={16} className="rdFilesIcon" />
                    : <IconFolderCloseRegular size={16} className="rdFilesIcon" />}
                  <HighlightedName name={entry.name} query={highlight} />
                </button>
                {open ? <ul className="rdFilesList">{renderSearchLevel(tree, entryPath, highlight)}</ul> : null}
              </li>
            )
          }
          if (entry.type === 'file') {
            return (
              <li key={entryPath} className="rdFilesGroup" data-files-entry="file" data-files-path={entryPath}>
                <button
                  type="button"
                  className="rdFilesRow"
                  onClick={() => { onOpen(entryPath) }}
                >
                  <FileTypeIcon path={entry.name} size={16} className="rdFilesIcon" />
                  <HighlightedName name={entry.name} query={highlight} />
                </button>
              </li>
            )
          }
          return (
            <li key={entryPath} className="rdFilesGroup" data-files-entry="other" data-files-path={entryPath}>
              <span className="rdFilesRow rdFilesName">{entry.name}</span>
            </li>
          )
        })}
      </>
    )
  }

  const rootLabel = root.split('/').filter((part) => part !== '').at(-1) ?? root
  const searchActive = trimmedQuery !== ''
  const result = searchActive ? search?.result : undefined
  const found = result?.kind === 'found' ? result : undefined
  const hintKey = found !== undefined && found.count === 0 ? searchEmptyHint(found) : undefined

  return (
    <div
      className="rdFiles"
      data-right-dock-files
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || event.defaultPrevented || event.nativeEvent.isComposing || query === '') return
        event.preventDefault()
        event.stopPropagation()
        setQuery('')
      }}
    >
      <div className="rdFilesHeader">
        <span className="rdFilesRoot" title={root}>{rootLabel}</span>
        <button
          type="button"
          className="rdFilesRefresh"
          aria-label={filesZh['search.placeholder']}
          title={filesZh['search.placeholder']}
          aria-expanded={searchBarOpen}
          data-files-search-toggle
          onClick={() => { setSearchBarOpen(!searchBarOpen) }}
        >
          <IconSearchOutlineRegular size={15} />
        </button>
        <button
          type="button"
          className="rdFilesRefresh"
          aria-label={filesZh.reload}
          title={filesZh.reload}
          onClick={() => { load(root) }}
        >
          <IconRefreshOutlineRegular size={15} />
        </button>
      </div>
      {searchBarOpen ? (
        <div className="rdFilesSearchBar">
          <div className="rdFilesSearchField">
            <button
              ref={settingsTrigger}
              type="button"
              className="rdFilesSearchTool"
              aria-label={filesZh['search.settings']}
              title={filesZh['search.settings']}
              aria-haspopup="dialog"
              aria-expanded={settingsOpen}
              data-files-search-settings-toggle
              onMouseDown={(event) => { if (settingsOpen) event.preventDefault() }}
              onClick={() => {
                if (settingsOpen) closeSettings(draftRules ?? preferences.rules, true)
                else { setDraftRules(preferences.rules); setSettingsOpen(true) }
              }}
            >
              <IconSearchOutlineRegular size={14} />
            </button>
            <input
              ref={searchInput}
              className="rdFilesSearchInput"
              type="search"
              value={query}
              placeholder={filesZh['search.placeholder']}
              aria-label={filesZh['search.placeholder']}
              autoComplete="off"
              spellCheck={false}
              data-files-search
              onChange={(event) => { setQuery(event.target.value) }}
              onKeyDown={(event) => {
                if (event.key !== 'Escape' || query === '' || event.nativeEvent.isComposing) return
                event.preventDefault()
                event.stopPropagation()
                setQuery('')
              }}
            />
            <button
              type="button"
              className="rdFilesSearchTool"
              aria-pressed={preferences.showHidden}
              aria-label={filesZh['search.showHidden']}
              title={filesZh['search.showHidden']}
              data-files-show-hidden
              onClick={() => { updatePreferences({ showHidden: !preferences.showHidden }) }}
            >
              <EyeIcon off={!preferences.showHidden} />
            </button>
            {query !== '' ? (
              <button
                type="button"
                className="rdFilesSearchTool"
                aria-label={filesZh['search.clear']}
                title={filesZh['search.clear']}
                data-files-search-clear
                onClick={() => { setQuery(''); searchInput.current?.focus() }}
              >
                <IconCloseOutlineRegular size={14} />
              </button>
            ) : null}
          </div>
        </div>
      ) : null}
      <p
        className={search === undefined ? 'rdFilesSearchStatus rdFilesSearchStatusIdle' : 'rdFilesSearchStatus'}
        aria-live="polite"
        data-files-search-status
      >
        {found !== undefined
          ? <span>{filesText(filesZh['search.results'], { count: String(found.count) })}</span>
          : null}
        {search?.pending === true
          ? <span className="rdFilesSearchSpinner" aria-hidden="true">…</span>
          : null}
      </p>
      {searchActive ? (
        <div className="rdFilesSearchBody" data-files-view="search" aria-busy={search?.pending === true}>
          {result?.kind === 'failed' ? (
            <div className="rdFilesSearchFailure" data-files-row="search-failed">
              <p className="rdFilesNote" role="alert">
                {filesText(filesZh['search.failed'], { message: result.message })}
              </p>
              <button
                type="button"
                className="rdFilesRetry"
                data-files-search-retry
                onClick={() => { setRetryToken((token) => token + 1) }}
              >
                {filesZh['search.retry']}
              </button>
            </div>
          ) : found !== undefined ? (
            <>
              <ul className="rdFilesList" role="tree" aria-label={filesZh.title} data-files-search-results>
                {renderSearchLevel(found.tree, root, found.query)}
              </ul>
              {found.count === 0 ? (
                <p className="rdFilesNote" data-files-row="search-empty">
                  <span>{filesZh['search.empty']}</span>
                  {hintKey !== undefined ? (
                    <span
                      className="rdFilesHint"
                      title={filesZh[hintKey]}
                      aria-label={filesZh[hintKey]}
                      data-files-search-hint
                    >
                      <IconInfoOutlineRegular size={11} />
                    </span>
                  ) : null}
                </p>
              ) : null}
              {found.truncated ? (
                <p className="rdFilesNote" data-files-row="search-truncated">
                  {filesText(filesZh['search.truncated'], { count: String(found.count) })}
                </p>
              ) : null}
              {found.incomplete ? (
                <p className="rdFilesNote" data-files-row="search-incomplete">{filesZh['search.incomplete']}</p>
              ) : null}
            </>
          ) : null}
        </div>
      ) : (
        <ul className="rdFilesList" role="tree" aria-label={filesZh.title} data-files-view="tree">
          {renderLevel(root)}
        </ul>
      )}
      {searchBarOpen && settingsOpen && draftRules !== undefined ? (
        <FilesSearchPanel
          rules={draftRules}
          respectGitignore={preferences.respectGitignore}
          trigger={settingsTrigger}
          onChange={setDraftRules}
          onRespectGitignore={(respectGitignore) => { updatePreferences({ respectGitignore }) }}
          onClose={(refocus) => { closeSettings(draftRules, refocus) }}
        />
      ) : null}
    </div>
  )
}
