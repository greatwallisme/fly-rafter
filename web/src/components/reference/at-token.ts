/** The `@` reference source's pure half: mention grammar, candidate
 * synthesis, pick outcomes, and the breadcrumb header (W6-b,
 * REQ-FR-WEB-W6B-6/7; dsh `ui-reference/src/client/index.ts` plus the shared
 * `packages/context/file-reference/src/grammar.ts`).
 *
 * Rows carry only what distinguishes them: a file names its parent directory
 * (nothing at the workspace root), a directory listing names none because its
 * breadcrumb already does, and a session names its workspace only when that
 * workspace is not the current one.
 */

import type { InputTriggerCandidate } from '../slash/menu.ts'

/** One file candidate (the `fileReferences.list` row). */
export interface FileReferenceCandidate {
  readonly kind: 'file' | 'directory'
  readonly path: string
}

/** One session candidate (the `sessionReferenceResolver` row). */
export interface SessionReferenceCandidate {
  readonly sessionId: string
  readonly label: string
  /** The canonical mention the host inserts (`@<id>`). */
  readonly mention: string
  readonly cwd?: string
  /** Whether the candidate sits in the session's own workspace. */
  readonly sameWorkspace?: boolean
  /** Whether the candidate is a child of the addressing session. */
  readonly child?: boolean
}

/** One pick outcome: a deeper literal text (drill) or an inserted reference. */
export type ReferencePickOutcome =
  | { readonly text: string, readonly continue: true }
  | { readonly insert: { readonly source: 'reference', readonly ref: string, readonly label: string,
      readonly appearance: 'file' | 'folder' | 'session', readonly clipboardText: string } }
  | undefined

/** One breadcrumb step (dsh `InputTriggerCrumb`). */
export interface InputTriggerCrumb {
  readonly label: string
  readonly value: string
  readonly current?: boolean
}

/** The candidate row's opaque payload (JSON in the `value` field). */
type ReferenceCandidateValue =
  | { readonly kind: 'file', readonly fileKind: 'file' | 'directory', readonly label: string,
      readonly mention: string }
  | { readonly kind: 'session', readonly label: string, readonly mention: string }

/**
 * Format a selected path as prompt text (dsh `formatFileMention` verbatim).
 * Whitespace uses the quoted `@"path"` grammar; a quoted directory keeps that
 * quote open after its trailing slash so completion can descend another level.
 * @param candidate - the selected file or directory.
 * @param preserveQuote - retain an explicitly opened quote even when unnecessary.
 * @returns the insertion value, or undefined for a path the grammar cannot
 * represent safely.
 */
export function formatFileMention(candidate: FileReferenceCandidate, preserveQuote: boolean): string | undefined {
  const path = candidate.kind === 'directory' ? `${candidate.path}/` : candidate.path
  if (/[\u0000-\u001F\u007F-\u009F"]/u.test(path)) return undefined
  const quoted = preserveQuote || /\s/u.test(path)
  if (!quoted) return `@${path}`
  if (candidate.kind === 'directory') return `@"${path}`
  return `@"${path}"`
}

/** The abbreviation of one absolute home path (dsh `abbreviateHomePath`: the
 * home prefix becomes `~`). */
export function abbreviateHomePath(path: string, home: string | undefined): string {
  if (home === undefined || home === '') return path
  const trimmed = path.replace(/[/\\]+$/u, '')
  if (trimmed === home.replace(/[/\\]+$/u, '')) return '~'
  if (trimmed.startsWith(`${home}/`) || trimmed.startsWith(`${home}\\`)) return `~${trimmed.slice(home.length)}`
  return path
}

/** One relative-age label (the reference rows' `time.*` dictionary). */
export function relativeAge(updatedAt: number, now: number): string {
  const seconds = Math.max(0, Math.round((now - updatedAt) / 1000))
  if (seconds < 60) return '刚刚'
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return `${String(minutes)} 分钟前`
  const hours = Math.floor(minutes / 60)
  if (hours < 24) return `${String(hours)} 小时前`
  const days = Math.floor(hours / 24)
  return `${String(days)} 天前`
}

/** One row's section heading. */
const SECTION_FILES = '文件'
const SECTION_DIRECTORIES = '目录'
const SECTION_SESSIONS = '会话'
const SECTION_SUBAGENTS = '子代理'

/**
 * Project one file candidate into a menu row (dsh `fileCandidate`).
 * @param preserveQuote - whether the user opened a quoted token.
 * @param withLocation - whether rows repeat their parent directory (they do
 * not while a breadcrumb header already names it).
 */
function fileRow(
  candidate: FileReferenceCandidate,
  preserveQuote: boolean,
  withLocation: boolean,
): readonly InputTriggerCandidate[] {
  const mention = formatFileMention(candidate, preserveQuote)
  if (mention === undefined) return []
  const slash = candidate.path.lastIndexOf('/')
  const name = candidate.path.slice(slash + 1)
  const parent = slash < 0 ? '' : candidate.path.slice(0, slash)
  const directory = candidate.kind === 'directory'
  const value: ReferenceCandidateValue = {
    kind: 'file',
    fileKind: candidate.kind,
    label: name,
    mention,
  }
  return [{
    name: `${name}${directory ? '/' : ''}`,
    ...(withLocation && parent !== '' ? { description: parent } : {}),
    icon: directory ? 'folder' : 'file',
    section: directory ? SECTION_DIRECTORIES : SECTION_FILES,
    value: JSON.stringify(value),
    ...(directory ? { drill: true } : {}),
  }]
}

/** Project one session candidate into a menu row (dsh `sessionCandidate`). */
function sessionRow(
  candidate: SessionReferenceCandidate,
  updatedAt: number,
  now: number,
  home: string | undefined,
): InputTriggerCandidate {
  const age = relativeAge(updatedAt, now)
  // Candidates are ranked by workspace affinity, so the location only tells
  // the user something when it is not the workspace they are already in.
  const location = candidate.sameWorkspace === true
    ? undefined
    : candidate.cwd === undefined ? '未知目录' : abbreviateHomePath(candidate.cwd, home)
  const value: ReferenceCandidateValue = {
    kind: 'session',
    label: candidate.label,
    mention: candidate.mention,
  }
  return {
    name: candidate.label,
    description: location === undefined ? age : `${location} · ${age}`,
    icon: 'session',
    section: candidate.child === true ? SECTION_SUBAGENTS : SECTION_SESSIONS,
    value: JSON.stringify(value),
  }
}

/**
 * Synthesize the `@` menu rows (dsh `ui-reference`'s `candidates` verbatim).
 * Child sessions close the session group; a variable-length file section
 * precedes them.
 * @param files - the file candidates.
 * @param sessions - the session candidates.
 * @param options - the live query facts plus the age clock and home path.
 */
export function composeReferenceRows(
  files: readonly FileReferenceCandidate[],
  sessions: readonly SessionReferenceCandidate[],
  options: {
    readonly quoted: boolean
    /** Whether a breadcrumb header carries the directory (rows then omit it). */
    readonly withHeader: boolean
    readonly now: number
    readonly home: string | undefined
    readonly updatedAtOf: (sessionId: string) => number
  },
): readonly InputTriggerCandidate[] {
  const child = sessions.filter(candidate => candidate.child === true)
  const ordinary = sessions.filter(candidate => candidate.child !== true)
  return [
    ...files.flatMap(candidate => fileRow(candidate, options.quoted, !options.withHeader)),
    ...child.map(candidate => sessionRow(candidate, options.updatedAtOf(candidate.sessionId), options.now, options.home)),
    ...ordinary.map(candidate => sessionRow(candidate, options.updatedAtOf(candidate.sessionId), options.now, options.home)),
  ]
}

/** Parse one row's opaque payload. */
function parseCandidate(value: string | undefined): ReferenceCandidateValue | undefined {
  if (value === undefined) return undefined
  try {
    return JSON.parse(value) as ReferenceCandidateValue
  } catch {
    return undefined
  }
}

/**
 * Route one pick to its outcome (dsh `onPick` verbatim). A directory row
 * carries two verbs: the drill action keeps the literal descent text and the
 * menu open, while the settling pick resolves the folder itself.
 * @param value - the row's opaque payload.
 * @param drill - whether the action was the drill (Tab / chevron / crumb).
 */
export function pickReference(value: string | undefined, drill: boolean): ReferencePickOutcome {
  const parsed = parseCandidate(value)
  if (parsed?.kind === 'file') {
    if (parsed.fileKind === 'directory' && drill) {
      return { text: parsed.mention, continue: true }
    }
    return {
      insert: {
        source: 'reference',
        ref: parsed.mention,
        label: parsed.fileKind === 'directory' ? `${parsed.label}/` : parsed.label,
        appearance: parsed.fileKind === 'directory' ? 'folder' : 'file',
        clipboardText: parsed.mention,
      },
    }
  }
  if (parsed?.kind === 'session') {
    return {
      insert: {
        source: 'reference',
        ref: parsed.mention,
        label: parsed.label,
        appearance: 'session',
        clipboardText: parsed.mention,
      },
    }
  }
  return undefined
}

/** Project one directory destination as the drill payload `pickReference`
 * already understands. */
function directoryValue(label: string, mention: string): string {
  const value: ReferenceCandidateValue = { kind: 'file', fileKind: 'directory', label, mention }
  return JSON.stringify(value)
}

/**
 * The breadcrumb of a drilled directory listing, from the workspace root down
 * to the directory being listed (dsh `crumbsFor` verbatim). Only a drill
 * produces one: a path the user typed carries its own context in the draft,
 * while a drill replaced that text with a deeper one and owes them the way
 * back.
 * @returns the crumbs, or undefined when this listing needs no header.
 */
export function crumbsFor(query: string, quoted: boolean, drilled: boolean): readonly InputTriggerCrumb[] | undefined {
  if (!drilled) return undefined
  const slash = query.lastIndexOf('/')
  if (slash < 0) return undefined
  const segments = query.slice(0, slash).split('/').filter(segment => segment !== '')
  const crumbs: InputTriggerCrumb[] = [{
    label: '根',
    value: directoryValue('根', quoted ? '@"' : '@'),
  }]
  for (const [index, segment] of segments.entries()) {
    const path = segments.slice(0, index + 1).join('/')
    const mention = formatFileMention({ path, kind: 'directory' }, quoted)
    // A trail whose steps cannot all be written back as mention text would
    // send the user somewhere they did not click; show no header instead.
    if (mention === undefined) return undefined
    crumbs.push({
      label: segment,
      value: directoryValue(segment, mention),
      ...(index === segments.length - 1 ? { current: true } : {}),
    })
  }
  return crumbs
}
