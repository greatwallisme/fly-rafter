/** Trigger detection: the dsh `ui-input-trigger/src/core/detect.ts` pure core
 * transcribed line-for-line (W6-b, REQ-FR-WEB-W6B-1).
 *
 * Zero React / DOM / cordis: `detectTrigger` reads the draft and the caret
 * only. The `@` grammar comes from the shared file-reference grammar
 * (`packages/context/file-reference/src/grammar.ts:31-38`), and the `/` scan
 * applies the same word-boundary rules, including the two URL carve-outs that
 * keep slashes inside URLs dead (a scheme separator `https:/…` and the second
 * slash of `//`).
 */

/** The trigger character a source binds to. */
export type TriggerChar = '/' | '@'

/** Where the token sits in the draft. */
export type TriggerPosition = 'leading' | 'inline'

/** Trigger availability tier (derived from the input phase by the caller). */
export interface TriggerGuard {
  /** `plain`: both chars live; `claimed`: `/` suppressed, `@` live; `frozen`: none. */
  readonly tier: 'plain' | 'claimed' | 'frozen'
}

/** The active `@` token ending at the caret (the shared grammar result). */
export interface ActiveAtToken {
  /** The complete token replaced when the user accepts a completion. */
  readonly prefix: string
  /** The path query after `@` or `@"`. */
  readonly query: string
  /** Whether the user opened a quoted path. */
  readonly quoted: boolean
}

/** One detected trigger token. */
export interface TriggerHit {
  readonly trigger: TriggerChar
  readonly query: string
  readonly quoted: boolean
  readonly position: TriggerPosition
  readonly span: { readonly start: number; readonly end: number }
}

const WORD_CHAR = /[\p{L}\p{N}_]/u
const WHITESPACE = /\s/u

/**
 * Extract an `@path` or `@"path with spaces` token at the cursor. An `@`
 * inside another token, such as an email address, is not a completion
 * trigger. (dsh `activeAtToken` verbatim.)
 * @param line - the current draft text.
 * @param cursorCol - the caret offset within that text.
 * @returns the active token, or undefined outside an `@` token.
 */
export function activeAtToken(line: string, cursorCol: number): ActiveAtToken | undefined {
  const beforeCursor = line.slice(0, cursorCol)
  const quoted = /(?:^|\s)(@"([^"]*))$/u.exec(beforeCursor)
  if (quoted?.[1] !== undefined && quoted[2] !== undefined) {
    return { prefix: quoted[1], query: quoted[2], quoted: true }
  }
  const plain = /(?:^|\s)(@([^\s]*))$/u.exec(beforeCursor)
  if (plain?.[1] === undefined || plain[2] === undefined) return undefined
  return { prefix: plain[1], query: plain[2], quoted: false }
}

/**
 * The word-boundary rule: a trigger char opens only at start-of-draft, after
 * whitespace (newlines included), or after punctuation. The two URL
 * carve-outs keep `/` dead inside URLs.
 */
function boundaryOk(draft: string, index: number, char: TriggerChar): boolean {
  if (index === 0) return true
  const prev = draft.charAt(index - 1)
  if (WHITESPACE.test(prev)) return true
  if (WORD_CHAR.test(prev)) return false
  if (char === '/') {
    if (prev === '/') return false
    if (prev === ':' && index >= 2 && !WHITESPACE.test(draft.charAt(index - 2))) return false
  }
  return true
}

/**
 * Detect a trigger token at the caret (dsh `detectTrigger` verbatim).
 *
 * `@` first uses the shared grammar, including an open quoted token that may
 * span whitespace. Slash detection scans left to the first whitespace;
 * slashes failing the word boundary are treated as ordinary token chars and
 * the scan continues (URL slashes). Guard tiers: `plain` = both chars live;
 * `claimed` = `/` fully suppressed, `@` live; `frozen` = none.
 *
 * @param draft - the full draft text.
 * @param caret - the caret offset into `draft`.
 * @param guard - the availability tier derived from the input phase.
 * @returns the hit with `query` = trigger-to-caret slice and `span` =
 * `{start: triggerIndex, end: caret}`, or null when no trigger is live.
 */
export function detectTrigger(draft: string, caret: number, guard: TriggerGuard): TriggerHit | null {
  if (guard.tier === 'frozen') return null
  const at = activeAtToken(draft, caret)
  if (at !== undefined) {
    const start = caret - at.prefix.length
    return {
      trigger: '@',
      query: at.query,
      quoted: at.quoted,
      position: draft.search(/\S/u) === start ? 'leading' : 'inline',
      span: { start, end: caret },
    }
  }
  for (let i = caret - 1; i >= 0; i--) {
    const ch = draft.charAt(i)
    if (WHITESPACE.test(ch)) return null
    if (ch !== '/') continue
    if (guard.tier === 'claimed') continue
    if (!boundaryOk(draft, i, ch)) continue
    return {
      trigger: ch,
      query: draft.slice(i + 1, caret),
      quoted: false,
      position: draft.search(/\S/u) === i ? 'leading' : 'inline',
      span: { start: i, end: caret },
    }
  }
  return null
}
