import { describe, expect, it } from 'vitest'
import {
  foldText,
  localizedValues,
  TextSearchIndex,
  type SearchKeys,
} from '../../src/components/ui-primitives/text-search.ts'

interface Row { readonly id: string; readonly title?: string; readonly description?: string }

const rows: readonly Row[] = [
  { id: 'compact', title: 'Compact context', description: 'Summarize earlier turns to free model context' },
  { id: 'clipboard-paste', title: 'Clipboard paste', description: 'Paste images and text into the composer' },
  { id: 'computer-use', title: 'Computer use', description: 'Control the mouse, keyboard, and screen' },
  { id: 'session-title', title: 'Session title', description: 'Generate a title for each session with a model' },
]
const keys = (row: Row): SearchKeys => ({ fuzzy: [row.id, row.title], substring: [row.description] })
const ids = (query: string, items: readonly Row[] = rows): string[] =>
  new TextSearchIndex(items, keys).search(query).map(row => row.id)

describe('localizedValues', () => {
  it('returns every language of a localized value', () => {
    expect(localizedValues(undefined)).toEqual([])
    expect(localizedValues('Plain')).toEqual(['Plain'])
    expect(localizedValues({ en: 'Filter', zh: '筛选' })).toEqual(['Filter', '筛选'])
  })
})

describe('foldText', () => {
  it('folds case, width, diacritics, and letter strokes', () => {
    expect(foldText('Café Notes')).toBe('cafe notes')
    expect(foldText('ＡＢＣ report')).toBe('abc report')
    expect(foldText('Łódź')).toBe('lodz')
    expect(foldText('がぎ')).toBe('がぎ')
    expect(foldText('\u0301')).toBe('')
  })
})

describe('TextSearchIndex.search', () => {
  it('returns the build list itself for a blank query', () => {
    const index = new TextSearchIndex(rows, keys)
    expect(index.search('   ')).toBe(rows)
  })

  it('ranks fuzzy prefixes, fuzzy substrings, fuzzy subsequences, then substring keys', () => {
    const items: readonly Row[] = [
      { id: 'notes', description: 'Keep model notes' },
      { id: 'mxoxdxexl' },
      { id: 'big-model' },
      { id: 'model-list' },
    ]
    expect(ids('model', items)).toEqual(['model-list', 'big-model', 'mxoxdxexl', 'notes'])
  })

  it('requires fuzzy subsequence matches to start at a word start', () => {
    const items: readonly Row[] = [
      { id: 'refactor', title: 'Refactor build pipeline' },
      { id: 'flash', title: 'DeepSeekFlash' },
      { id: 'zh', title: '插件筛选' },
    ]
    expect(ids('fab', items)).toEqual([])
    expect(ids('rbp', items)).toEqual(['refactor'])
    expect(ids('sflsh', items)).toEqual(['flash'])
    expect(ids('件选', items)).toEqual(['zh'])
    expect(ids('bz', [{ id: 'foo-bar baz' }])).toEqual(['foo-bar baz'])
  })

  it('prefers word-boundary matches within the subsequence tier', () => {
    expect(ids('ftr', [{ id: 'filter' }, { id: 'f-t-r-x' }])).toEqual(['f-t-r-x', 'filter'])
  })

  it('keeps build order among equal matches', () => {
    const items: readonly Row[] = [{ id: 'open-z' }, { id: 'open-a' }, { id: 'x-open' }]
    expect(ids('open', items)).toEqual(['open-z', 'open-a', 'x-open'])
  })

  it('requires every query term to match', () => {
    expect(ids('paste composer')).toEqual(['clipboard-paste'])
    expect(ids('paste mouse')).toEqual([])
    expect(ids('plgn mngr', [{ id: 'Open plugin manager' }, { id: 'Open plugin list' }]))
      .toEqual(['Open plugin manager'])
  })

  it('matches substring keys only as contiguous substrings', () => {
    expect(ids('mouse')).toEqual(['computer-use'])
    expect(ids('invoice')).toEqual([])
  })

  it('matches every language of localized values', () => {
    const items = [
      { id: 'plugin-filter', title: { en: 'Plugin filter', zh: '插件筛选' }, description: { en: 'Filter by name', zh: '按名称筛选' } },
    ]
    const localizedKeys = (item: typeof items[number]): SearchKeys => ({
      fuzzy: [item.id, ...localizedValues(item.title)],
      substring: localizedValues(item.description),
    })
    const search = (query: string) => new TextSearchIndex(items, localizedKeys).search(query)
    expect(search('筛选')).toEqual(items)
    expect(search('名称')).toEqual(items)
    expect(search('plugin 筛选')).toEqual(items)
    expect(search('选筛')).toEqual([])
  })

  it('ignores case, width, and diacritics', () => {
    const items: readonly Row[] = [{ id: 'ＷＥＢ-search', description: 'Café résumé' }]
    expect(ids('web', items)).toEqual(['ＷＥＢ-search'])
    expect(ids('WEB', items)).toEqual(['ＷＥＢ-search'])
    expect(ids('cafe', items)).toEqual(['ＷＥＢ-search'])
    expect(ids('RESUME', items)).toEqual(['ＷＥＢ-search'])
  })

  it('applies the same normalization to fuzzy subsequences and astral word starts', () => {
    expect(ids('ｃｐｔ', [{ id: 'Compact' }])).toEqual(['Compact'])
    expect(ids('lodz', [{ id: 'Łódź' }])).toEqual(['Łódź'])
    expect(ids('か', [{ id: 'が' }])).toEqual([])
    expect(ids('𠀀b', [{ id: '中𠀀x-b' }])).toEqual(['中𠀀x-b'])
  })

  it('treats a term made only of combining marks as no term', () => {
    const items: readonly Row[] = [{ id: 'alpha' }, { id: 'beta' }]
    expect(new TextSearchIndex(items, row => ({ fuzzy: [row.id] })).search('\u0301')).toBe(items)
    expect(ids('\u0301 beta', items)).toEqual(['beta'])
  })

  it('terminates when a later word-start occurrence cannot complete the subsequence', () => {
    expect(ids('ab', [{ id: 'ab a' }])).toEqual(['ab a'])
    expect(ids('ab', [{ id: 'a' }])).toEqual([])
  })

  it('orders fuzzy subsequence hits by fuzzysort score', () => {
    // Word starts outrank letters scattered inside one word (dsh util-text-search).
    expect(ids('ftr', [{ id: 'filter' }, { id: 'f-t-r-x' }])).toEqual(['f-t-r-x', 'filter'])
  })

  it('finds a word-start match when an earlier letter mid-word would align first', () => {
    // fuzzysort aligns `plg` on the `p` inside `Open` and `cpt` on the `c` inside `Script`.
    expect(ids('plg', [{ id: 'Open plugin manager' }])).toEqual(['Open plugin manager'])
    expect(ids('cpt', [{ id: 'Script compact' }])).toEqual(['Script compact'])
  })

  it('scores every term of a multi-term query against the same key', () => {
    expect(ids('plgn mngr', [{ id: 'Open plugin manager' }, { id: 'Open plugin list' }]))
      .toEqual(['Open plugin manager'])
    expect(ids('plgn plg', [{ id: 'Open plugin manager' }])).toEqual(['Open plugin manager'])
  })

  it('skips absent and empty values', () => {
    const items: readonly Row[] = [{ id: '' }, { id: 'kept', title: '' }]
    expect(new TextSearchIndex(items, row => ({ fuzzy: [row.id, row.title, undefined], substring: [undefined, ''] })).search('kept'))
      .toEqual([items[1]])
    expect(new TextSearchIndex(items, () => ({})).search('kept')).toEqual([])
  })

  it('reuses prepared keys across update and returns what a fresh build returns', () => {
    const index = new TextSearchIndex(rows, keys)
    const queries = ['cpt', 'model', 'mouse', 'paste composer', 'ses tit']
    for (const query of queries) index.search(query)
    const changed = [...rows].reverse().filter(row => row.id !== 'computer-use')
    const next = index.update(changed, keys)
    const fresh = new TextSearchIndex(changed, keys)
    for (const query of queries) expect(next.search(query)).toEqual(fresh.search(query))
    expect(next.search('')).toEqual(changed)
    expect(index.search('')).toBe(rows)
  })

  it('update builds an independent index over the new list', () => {
    const first = new TextSearchIndex(rows, keys)
    const next = first.update([{ id: 'other' }], keys)
    expect(next.search('other').map(row => row.id)).toEqual(['other'])
    expect(first.search('compact').map(row => row.id)).toEqual(['compact'])
  })
})
