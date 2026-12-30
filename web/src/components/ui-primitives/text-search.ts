/**
 * Shared search over one list: every query term must match; fuzzy keys match
 * as subsequences starting at a word boundary, substring keys require a
 * contiguous match. Ties keep input order (dsh `@deepseek-ai/dsh-util-text-search`).
 */

/** The text one item offers to a search; absent and empty values never match. */
export interface SearchKeys {
  /** Short identifying text matched as substrings or word-start fuzzy subsequences, ranked first. */
  readonly fuzzy?: readonly (string | undefined)[]
  /** Longer text and opaque ids matched only as contiguous substrings. */
  readonly substring?: readonly (string | undefined)[]
}

/** One item's keys prepared at build. */
interface PreparedKeys {
  readonly fuzzy: readonly string[]
  readonly substring: readonly string[]
}

/** Tier bases; a fuzzy subsequence hit adds a score in [0, 1) to its base. */
const FUZZY_PREFIX = 4
const FUZZY_SUBSTRING = 3
const FUZZY_SUBSEQUENCE = 2
const SUBSTRING = 1

const PRINTABLE_ASCII = /^[\x20-\x7e]*$/
const DIACRITIC = /[\u0300-\u036f]/gu
const STROKED: Readonly<Record<string, string>> = {
  'ø': 'o', 'Ø': 'O', 'ł': 'l', 'Ł': 'L', 'đ': 'd', 'Đ': 'D', 'ð': 'd', 'Ð': 'D', 'ı': 'i', 'ħ': 'h', 'Ħ': 'H', 'ŧ': 't', 'Ŧ': 'T',
}
const STROKED_CHAR = /[øØłŁđĐðÐıħĦŧŦ]/gu
const WORD_CHAR = /[\p{L}\p{N}]/u
const UPPER = /\p{Lu}/u
const LOWER = /\p{Ll}/u
const UNSPACED = /[\p{scx=Han}\p{scx=Hira}\p{scx=Kana}\p{scx=Hang}]/u

/** Every language of a localized value. */
export function localizedValues(text: string | Readonly<Record<string, string>> | undefined): readonly string[] {
  if (text === undefined) return []
  return typeof text === 'string' ? [text] : Object.values(text)
}

function codePointAt(text: string, index: number): string {
  return String.fromCodePoint(text.codePointAt(index) ?? 0)
}

function codePointBefore(text: string, index: number): string {
  const low = text.charCodeAt(index - 1)
  const start = low >= 0xdc00 && low <= 0xdfff && index >= 2 ? index - 2 : index - 1
  return codePointAt(text, start)
}

function wordStart(text: string, index: number): boolean {
  if (index === 0) return true
  const char = codePointAt(text, index)
  const previous = codePointBefore(text, index)
  return !WORD_CHAR.test(previous) || UNSPACED.test(char) || (UPPER.test(char) && LOWER.test(previous))
}

function strip(value: string): string {
  if (PRINTABLE_ASCII.test(value)) return value
  return value.normalize('NFKD').replace(DIACRITIC, '').normalize('NFKC').replace(STROKED_CHAR, char => STROKED[char] ?? char)
}

/** Case-, width-, and diacritic-insensitive comparison form. */
export function foldText(value: string): string {
  return strip(value).toLowerCase()
}

function inOrder(term: string, text: string): boolean {
  let at = 0
  for (const char of term) {
    at = text.indexOf(char, at)
    if (at === -1) return false
    at += char.length
  }
  return true
}

/**
 * Best word-start subsequence score of one term over one key, in [0, 1), or
 * undefined when no word-start subsequence matches.
 */
function subsequenceScore(term: string, stripped: string, folded: string): number | undefined {
  if (term === '' || !inOrder(term, folded)) return undefined
  const chars = [...term]
  const first = chars[0] ?? ''
  const starts: number[] = []
  let cursor = 0
  while (cursor < folded.length) {
    starts.push(cursor)
    cursor += codePointAt(folded, cursor).length
  }
  let best: number | undefined
  for (const start of starts) {
    if (codePointAt(folded, start) !== first || !wordStart(stripped, start)) continue
    const indices: number[] = []
    let at = start
    let matched = true
    for (const char of chars) {
      const found = folded.indexOf(char, at)
      if (found === -1) {
        matched = false
        break
      }
      indices.push(found)
      at = found + char.length
    }
    if (!matched) continue
    const wordHits = indices.filter(index => wordStart(stripped, index)).length
    const consecutive = indices.slice(1).filter((index, position) => index === (indices[position] ?? -9) + 1).length
    const span = (indices[indices.length - 1] ?? 0) - (indices[0] ?? 0) + 1
    const density = Math.min(1, chars.length / span)
    const score = 0.4 * (wordHits / chars.length)
      + 0.3 * (chars.length > 1 ? consecutive / (chars.length - 1) : 1)
      + 0.29 * density
    best = best === undefined ? score : Math.max(best, score)
  }
  return best === undefined ? undefined : Math.min(best, 0.99)
}

function prepareKeys(keys: SearchKeys): PreparedKeys {
  const fuzzy: string[] = []
  for (const value of keys.fuzzy ?? []) {
    if (value === undefined || value === '') continue
    const stripped = strip(value)
    fuzzy.push(stripped)
  }
  const substring: string[] = []
  for (const value of keys.substring ?? []) {
    if (value === undefined || value === '') continue
    substring.push(foldText(value))
  }
  return { fuzzy, substring }
}

function termScore(term: string, keys: PreparedKeys): number | undefined {
  let best: number | undefined
  const take = (score: number): void => { best = best === undefined ? score : Math.max(best, score) }
  for (const name of keys.fuzzy) {
    const folded = name.toLowerCase()
    const at = folded.indexOf(term)
    if (at === 0) take(FUZZY_PREFIX)
    else if (at > 0) take(FUZZY_SUBSTRING)
    else {
      const score = subsequenceScore(term, name, folded)
      if (score !== undefined) take(FUZZY_SUBSEQUENCE + score)
    }
  }
  for (const text of keys.substring) {
    if (text.includes(term)) take(SUBSTRING)
  }
  return best
}

/**
 * Search index over one list: keys are prepared once and each query filters
 * and ranks without re-reading the items.
 */
export class TextSearchIndex<T> {
  readonly #items: readonly T[]
  readonly #keys: readonly PreparedKeys[]

  /**
   * Prepare every key of every item.
   * @param items - candidates in display order, which ties keep.
   * @param keys - the search text of one item, called once per item.
   */
  constructor(items: readonly T[], keys: (item: T) => SearchKeys) {
    this.#items = items
    this.#keys = items.map(item => prepareKeys(keys(item)))
  }

  /**
   * Build an index over a changed list; the previous index stays valid.
   * @param items - complete new list in display order.
   * @param keys - the search text of one item.
   * @returns a new index over `items`.
   */
  update(items: readonly T[], keys: (item: T) => SearchKeys): TextSearchIndex<T> {
    return new TextSearchIndex(items, keys)
  }

  /**
   * Filter and rank the indexed items by a query.
   * @param query - the user's search text.
   * @returns the build list for a blank query; otherwise items matching every
   * term, best total score first and build order on ties.
   */
  search(query: string): readonly T[] {
    const terms = query.trim().split(/\s+/u)
      .map(term => foldText(term))
      .filter(term => term !== '')
    if (terms.length === 0) return this.#items
    const ranked: { readonly index: number; readonly score: number }[] = []
    this.#keys.forEach((itemKeys, index) => {
      let score = 0
      for (const term of terms) {
        const hit = termScore(term, itemKeys)
        if (hit === undefined) return
        score += hit
      }
      ranked.push({ index, score })
    })
    ranked.sort((left, right) => right.score - left.score || left.index - right.index)
    return ranked.map(entry => this.#items[entry.index] as T)
  }
}
