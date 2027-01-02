/** The right dock's workspace search helpers: rule normalization and the
 * default rule list, preference read/changed/round-trip storage, the
 * synthesized result tree, highlight ranges, and the empty-result hints
 * (dsh `ui-sidebar-files` search-rules / search-tree / search-preferences). */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  addRule,
  buildSearchTree,
  changedSearchPreferences,
  defaultRules,
  defaultSearchPreferences,
  enabledPaths,
  isDefaultRules,
  loadSearchPreferences,
  matchRanges,
  normalizeRulePath,
  readSearchPreferences,
  removeRule,
  saveSearchPreferences,
  SEARCH_PREFERENCES_KEY,
  searchEmptyHint,
  searchWorkspaceKey,
  setRuleEnabled,
} from '../../src/components/rightdock/files-search.ts'
import { FilesSearchPanel } from '../../src/components/rightdock/files-search-panel.tsx'
import { FilesBody } from '../../src/components/rightdock/files-body.tsx'
import type { RpcCaller } from '../../src/transport/rpc.ts'

describe('workspace search rules', () => {
  it('normalizes a typed path and refuses invalid shapes', () => {
    expect(normalizeRulePath('  node_modules  ')).toEqual({ kind: 'ok', path: 'node_modules' })
    expect(normalizeRulePath('src\\generated//x/')).toEqual({ kind: 'ok', path: 'src/generated/x' })
    expect(normalizeRulePath('./dist')).toEqual({ kind: 'ok', path: 'dist' })
    expect(normalizeRulePath('./a/./b')).toEqual({ kind: 'invalid', reason: 'parent' })
    expect(normalizeRulePath('$RECYCLE.BIN')).toEqual({ kind: 'ok', path: '$RECYCLE.BIN' })
    expect(normalizeRulePath('System Volume Information')).toEqual({ kind: 'ok', path: 'System Volume Information' })
    expect(normalizeRulePath('')).toEqual({ kind: 'invalid', reason: 'empty' })
    expect(normalizeRulePath('   ')).toEqual({ kind: 'invalid', reason: 'empty' })
    expect(normalizeRulePath('a\0b')).toEqual({ kind: 'invalid', reason: 'nul' })
    expect(normalizeRulePath('/abs')).toEqual({ kind: 'invalid', reason: 'absolute' })
    expect(normalizeRulePath('C:/x')).toEqual({ kind: 'invalid', reason: 'absolute' })
    expect(normalizeRulePath('~')).toEqual({ kind: 'invalid', reason: 'absolute' })
    expect(normalizeRulePath('a/../b')).toEqual({ kind: 'invalid', reason: 'parent' })
    expect(normalizeRulePath('a/*.log')).toEqual({ kind: 'invalid', reason: 'glob' })
    expect(normalizeRulePath('a/[x]')).toEqual({ kind: 'invalid', reason: 'glob' })
    expect(normalizeRulePath('!x')).toEqual({ kind: 'invalid', reason: 'glob' })
  })

  it('keeps the default list and edits it without duplicates', () => {
    const defaults = defaultRules()
    expect(isDefaultRules(defaults)).toBe(true)
    expect(defaults[0]).toEqual({ path: '.git', enabled: true })
    expect(defaults.at(-1)).toEqual({ path: 'System Volume Information', enabled: true })
    const added = addRule(defaults, 'dist')
    expect(added.kind).toBe('ok')
    if (added.kind !== 'ok') return
    expect(added.rules[0]).toEqual({ path: 'dist', enabled: true })
    expect(added.rules.filter(rule => rule.path === 'dist')).toHaveLength(1)
    expect(isDefaultRules(added.rules)).toBe(false)
    const toggled = setRuleEnabled(added.rules, 'dist', false)
    expect(enabledPaths(toggled)).not.toContain('dist')
    expect(removeRule(toggled, 'dist').some(rule => rule.path === 'dist')).toBe(false)
    expect(addRule(defaults, '  ').kind).toBe('invalid')
    expect(addRule(defaults, 'node_modules').kind).toBe('ok')
  })

  it('reads stored preferences per field and stores only changed fields', () => {
    const defaults = defaultSearchPreferences()
    expect(defaults.showHidden).toBe(false)
    expect(defaults.respectGitignore).toBe(true)
    expect(readSearchPreferences(null)).toEqual(defaults)
    expect(readSearchPreferences('x')).toEqual(defaults)
    const read = readSearchPreferences({
      rules: [
        { path: 'dist', enabled: false },
        { path: 'dist', enabled: true },
        { path: '/abs', enabled: true },
        'bad',
        { path: 'keep', enabled: true },
      ],
      showHidden: 'yes',
      respectGitignore: false,
    })
    expect(read.rules).toEqual([
      { path: 'dist', enabled: false },
      { path: 'keep', enabled: true },
    ])
    expect(read.showHidden).toBe(false)
    expect(read.respectGitignore).toBe(false)
    expect(readSearchPreferences({ rules: [] }).rules).toEqual([])
    expect(changedSearchPreferences(defaults)).toBeUndefined()
    expect(changedSearchPreferences({ ...defaults, showHidden: true })).toEqual({ showHidden: true })
    expect(changedSearchPreferences({ ...defaults, rules: [] })).toEqual({ rules: [] })
  })

  it('round-trips one workspace preference through storage and keys roots like dsh', () => {
    const store = new Map<string, string>()
    const storage = {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => { store.set(key, value) },
    }
    expect(searchWorkspaceKey('/work/repo/')).toBe('/work/repo')
    expect(searchWorkspaceKey('/')).toBe('/')
    expect(searchWorkspaceKey('C:\\')).toBe('C:\\')
    expect(loadSearchPreferences(storage, '/work/repo')).toEqual(defaultSearchPreferences())
    const custom = { ...defaultSearchPreferences(), showHidden: true }
    saveSearchPreferences(storage, '/work/repo/', custom)
    expect(loadSearchPreferences(storage, '/work/repo')).toEqual(custom)
    expect(loadSearchPreferences(storage, '/work/other')).toEqual(defaultSearchPreferences())
    const raw = JSON.parse(store.get(SEARCH_PREFERENCES_KEY) ?? '{}') as Record<string, unknown>
    expect(raw).toEqual({ '/work/repo': { showHidden: true } })
    saveSearchPreferences(storage, '/work/repo', defaultSearchPreferences())
    expect(JSON.parse(store.get(SEARCH_PREFERENCES_KEY) ?? '{}')).toEqual({})
  })
})

describe('workspace search result tree and highlight ranges', () => {
  it('synthesizes every ancestor level, fully expanded, in first-seen order', () => {
    const tree = buildSearchTree('/w', [
      { path: 'src/app/main.ts', type: 'file' },
      { path: 'src', type: 'directory' },
      { path: 'notes.md', type: 'file' },
    ])
    expect(tree.root).toBe('/w')
    expect(Object.keys(tree.levels)).toEqual(['/w', '/w/src', '/w/src/app'])
    expect(tree.levels['/w']?.entries).toEqual([
      { name: 'src', type: 'directory' },
      { name: 'notes.md', type: 'file' },
    ])
    expect(tree.levels['/w/src']?.entries).toEqual([{ name: 'app', type: 'directory' }])
    expect(tree.levels['/w/src/app']?.entries).toEqual([{ name: 'main.ts', type: 'file' }])
    expect(tree.expanded).toEqual(['/w', '/w/src', '/w/src/app'])
    const empty = buildSearchTree('/', [])
    expect(empty.levels['/']?.entries).toEqual([])
    expect(empty.expanded).toEqual(['/'])
    const matchedDirectory = buildSearchTree('/w', [{ path: 'src', type: 'directory' }])
    expect(matchedDirectory.levels['/w']?.entries).toEqual([{ name: 'src', type: 'directory' }])
    expect(matchedDirectory.levels['/w/src']?.entries).toEqual([])
  })

  it('finds case-insensitive highlight ranges and ignores an empty query', () => {
    expect(matchRanges('Button.tsx', 'button')).toEqual([[0, 6]])
    expect(matchRanges('aBUTTONb', 'button')).toEqual([[1, 7]])
    expect(matchRanges('button-button', 'button')).toEqual([[0, 6], [7, 13]])
    expect(matchRanges('Button.tsx', '')).toEqual([])
    expect(matchRanges('a.b', '.')).toEqual([[1, 2]])
  })

  it('names the filters that may hide matches for an empty result', () => {
    expect(searchEmptyHint({ hiddenLeftOut: false, excluded: false, ignored: false })).toBeUndefined()
    expect(searchEmptyHint({ hiddenLeftOut: true, excluded: false, ignored: false })).toBe('search.emptyHint.hidden')
    expect(searchEmptyHint({ hiddenLeftOut: false, excluded: true, ignored: true })).toBe('search.emptyHint.excludedIgnored')
    expect(searchEmptyHint({ hiddenLeftOut: true, excluded: true, ignored: true })).toBe('search.emptyHint.all')
    expect(searchEmptyHint({ hiddenLeftOut: true, excluded: true, ignored: false })).toBe('search.emptyHint.both')
  })
})

describe('workspace search UI seats', () => {
  it('renders the exclusion settings dialog with the default rule list', () => {
    const html = renderToStaticMarkup(createElement(FilesSearchPanel, {
      rules: defaultRules(),
      respectGitignore: true,
      trigger: { current: null },
      onChange: () => {},
      onRespectGitignore: () => {},
      onClose: () => {},
    }))
    expect(html).toContain('data-files-search-settings')
    expect(html).toContain('排除的文件和目录')
    expect(html).toContain('只影响搜索结果，不影响文件树。')
    expect(html).toContain('尊重忽略文件（.gitignore 等）')
    expect(html).toContain('data-files-respect-gitignore')
    expect(html).toContain('data-files-rule="node_modules"')
    expect(html).toContain('添加文件或目录')
    // The default list hides no restore control.
    expect(html).not.toContain('data-files-settings-restore')
    const custom = renderToStaticMarkup(createElement(FilesSearchPanel, {
      rules: [{ path: 'dist', enabled: false }],
      respectGitignore: false,
      trigger: { current: null },
      onChange: () => {},
      onRespectGitignore: () => {},
      onClose: () => {},
    }))
    expect(custom).toContain('data-files-settings-restore')
    expect(custom).toContain('rdFilesRuleOff')
    expect(custom).toContain('data-files-rule="dist"')
  })

  it('offers the search-bar toggle beside the listing tree', () => {
    const rpc: RpcCaller = { call: () => Promise.resolve({ ok: true, value: { path: '/r', entries: [], truncated: false } }) }
    const html = renderToStaticMarkup(createElement(FilesBody, {
      rpc, sessionId: 's', root: '/home/proj/repo', onOpen: () => {},
    }))
    expect(html).toContain('data-files-search-toggle')
    expect(html).toContain('data-files-search-status')
    expect(html).not.toContain('data-files-search-bar')
    expect(html).toContain('data-files-view="tree"')
  })
})
