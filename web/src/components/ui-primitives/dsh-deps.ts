/** Local mirror of the external `@deepseek-ai/*` types and helpers the ported
 * tool-card layer imports. The copied components keep their dsh source lines; this
 * module supplies the symbols those lines name, re-homed onto fr's flat event
 * model (there is no dsh conversation-view engine here, so the engine-facing
 * types are the structural minimum the code actually reads). */

import type { ReactNode } from 'react'

// ---------------------------------------------------------------------------
// Tool call blocks (dsh `dsh-client-ui-chat` / `dsh-client-ui-conversation`)
// ---------------------------------------------------------------------------

/** One content block of a settled tool result. Read by discriminant (`type`)
 * and the optional textual arm; other shapes are pretty-printed by callers. */
export interface ContentBlock {
  readonly type: string
  readonly text?: string
  readonly [key: string]: unknown
}

/** Top-level JSON as a tool-call argument value. */
export type JsonValue = null | boolean | number | string | JsonValue[] | { readonly [key: string]: JsonValue }

/** The lazy argument view a tool block carries (the subset the cards read). */
export interface ToolArgs {
  /** Whether the named field's value is fully present. */
  complete(key: string): boolean
  /** Whether the named field has begun. */
  has(key: string): boolean
  /** The decoded string value, or undefined. */
  text(key: string): string | undefined
  /** The decoded string length in characters, optionally stepped. */
  stringLength(key: string, options?: { readonly step?: number; readonly offset?: number }): number | undefined
}

/** Identity and placement shared by tool preparation and dispatch. */
interface ToolCallHead {
  readonly callId: string
  /** Parent Tool call for a PTC dispatch start; absent on a root Session call. */
  readonly parentCallId?: string
  readonly name: string
  readonly turn: number
  readonly step: number
  /** Unix epoch ms when this stage began. */
  readonly time: number
  /** Child calls owned by this call, in dispatch order. */
  readonly subCalls: readonly ToolCallBlock[]
  readonly args: ToolArgs
}

/** A named model call whose arguments are not yet available to tool views. */
export interface PreparingToolCall extends ToolCallHead { readonly phase: 'preparing' }

/** A dispatched tool call with complete arguments and no result yet. */
export interface StartedToolCall extends ToolCallHead {
  readonly phase: 'start'
  readonly argsRaw: string
}

/** A tool still preparing or awaiting its result. */
export type RunningToolCall = PreparingToolCall | StartedToolCall

/** One settled tool call with its result content and structured error. */
export interface ToolResultNode {
  readonly kind: 'tool-result'
  readonly seq: number
  readonly time: number
  readonly callId: string
  readonly parentCallId?: string
  readonly name: string
  readonly args: ToolArgs
  /** Call head backfilled from the in-window tool/call; null when truncated. */
  readonly call: { readonly name: string; readonly argsRaw: string } | null
  /** Unix epoch ms of the paired tool/call when still in-window. */
  readonly callTime: number | null
  readonly content: readonly ContentBlock[]
  readonly isError: boolean
  readonly error?: { readonly name: string; readonly code: string; readonly reason?: string }
  readonly meta?: unknown
  readonly subCalls: readonly ToolCallBlock[]
}

/** One preparing, dispatched, or settled call, recursively owning children. */
export type ToolCallBlock = RunningToolCall | ToolResultNode

/** A dispatched or settled call (the preparation stage excluded). */
export type StartedToolCallBlock = StartedToolCall | ToolResultNode

/** Open/close + toggle state one disclosure owns. */
export type UseDisclosure = () => {
  readonly expanded: boolean
  readonly setExpanded: (open: boolean) => void
  readonly toggle: () => void
}

/** Options accepted when a row opens a workspace file. */
export interface OpenFileOptions { readonly line?: number }

// ---------------------------------------------------------------------------
// Slot / locale / dispatch contracts (dsh `dsh-client-ui-slots` & tool contract)
// ---------------------------------------------------------------------------

import type { ConversationKey, ConversationTranslate } from '../conversation-locale.ts'

/** The translator seat a tool view consumes. */
export type TranslateNS<_N extends string = 'conversation'> = ConversationTranslate

/** The locale key union for the conversation namespace. */
export type LocaleKeysOf<_N extends string = 'conversation'> = ConversationKey

/** The locale props seat a tool view receives. */
export interface PropsLocale<_N extends string = 'conversation'> { readonly t: ConversationTranslate }

/** A stable reader over a session-scoped observable value. */
export type HostObservable<T> = (selector: (value: T) => unknown) => void

/** The hook props an injected face adds to a tool view. */
export type InjectFace<_I extends object> = object

/** Stage-specific tool data. */
export type ToolCallPhaseProps =
  | { readonly phase: 'preparing'; readonly block: PreparingToolCall }
  | { readonly phase: 'start'; readonly block: StartedToolCall }
  | { readonly phase: 'result'; readonly block: ToolResultNode }

/** The stage a tool call is in (the discriminant the rows branch on). */
export type ToolCallPhase = 'preparing' | 'start' | 'result'

/** A projection selector: reads one snapshot value from a session projection. */
export type UseProjection = <T>(key: string, selector: (view: any) => T) => T | undefined

/** A session snapshot selector (the dsh `useSession`). */
export type UseSession = <T>(selector: (snapshot: { readonly hasMore: boolean }) => T) => T

/** A whole-session-list selector (the dsh `useSessions`). */
export type UseSessions = <T>(selector: (list: { readonly byId: Readonly<Record<string, { readonly cwd: string }>> }) => T) => T

/** The durable task list preceding one Tool invocation. */
export interface TodoBaseline { readonly todos: readonly TodoItem[] | undefined }

/** Session-owned call lookup read through a target observable. */
export interface TodoHistory { get(callId: string): TodoBaseline | undefined }

/** The task-list hook seat a row receives. */
export type UseTodoHistory = <T>(selector: (history: TodoHistory | undefined) => T) => T

/** Owner currency supplied to every atomic Tool view (the slice fr provides). */
export interface ToolCallOwnerProps {
  readonly useDisclosure: UseDisclosure
  readonly callId: string
  readonly toolName: string
  readonly cwd?: string | undefined
  readonly home?: string | undefined
  readonly openFile?: ((path: string, options?: OpenFileOptions) => void) | undefined
  readonly loadImage: MessageImageLoader
  readonly inspect?: (() => void) | undefined
  // Carried on the phase props so every row destructures them uniformly.
  readonly useProjection?: UseProjection | undefined
  readonly useSession?: UseSession | undefined
  readonly useSessions?: UseSessions | undefined
  readonly useTodoHistory?: UseTodoHistory | undefined
  readonly sessionId?: string | undefined
  readonly revealPanel?: ((callId: string) => boolean) | undefined
  readonly reviewPanel?: ((callId: string, record: UserQuestionRecord) => boolean) | undefined
}

/** Full props of a registered atomic Tool view. `block` is the stage block; the
 * row reads the stage through `ToolCallBlock`'s own shape (`phase` on a running
 * call, `kind: 'tool-result'` once settled). */
export type ToolCallViewProps = ToolCallOwnerProps & PropsLocale & {
  readonly block: ToolCallBlock
  /** The declared child image-slot dispatcher (absent rows never call it). */
  readonly renderSlot?: ((key: string) => ReactNode) | undefined
}

/** Full props of the tool call-tree renderer. */
export interface ToolTreeProps {
  readonly renderSlot: PropsRenderSlots<'tool.call.toolview'>['renderSlot']
  readonly node: { readonly data: { readonly root: ToolCallBlock } }
  readonly cwd?: string | undefined
  readonly openFile?: ((path: string, options?: OpenFileOptions) => void) | undefined
  readonly inspectCall?: ((callId: string) => void) | undefined
  readonly loadImage: MessageImageLoader
  readonly useDisclosure: UseDisclosure
  readonly useHostInfo: <T>(selector: (info: { readonly home: string }) => T) => T
  readonly t: ConversationTranslate
}

export interface MessageImageLoader {
  (attachment: ImageAttachmentRef): Promise<string>
  peek?: (attachment: ImageAttachmentRef) => string | undefined
}

/** Declared child-slot dispatch shape (the gallery is the single consumer). */
export interface SlotMap {
  'tool.call.toolview': unknown
  'tool.call.images': unknown
}

/** The slot renderer share a tool view receives for its declared children. */
export type PropsRenderSlots<S extends keyof SlotMap> = {
  readonly renderSlot: (
    key: S,
    owner: unknown,
    options?: { readonly entryKey?: string; readonly fallback?: ReactNode },
  ) => ReactNode
}

// ---------------------------------------------------------------------------
// Conversation view engine (the structural subset the task-history module names)
// ---------------------------------------------------------------------------

export type ConversationViewNode = {
  readonly key: string
  readonly kind: string
  readonly id: string
  readonly target: string
  readonly data: unknown
}

/** One business event-to-node state machine (structural; fr does not run it). */
export interface ConversationNodeDefinition<State = unknown> {
  readonly kind: string
  readonly target?: string
  match(event: { readonly type: string; readonly seq: number; readonly data: unknown }): { readonly id: string; readonly role: 'start' } | null
  start(context: unknown, match: unknown, reader: { previous<S>(kind: string): { readonly state: S } | undefined }): State
  update(context: { readonly state: State }): State
  publication?(): 'none' | 'immediate'
  buildViewNode?(context: { readonly key: string; readonly kind: string; readonly id: string; readonly state: State | undefined; readonly target?: string }): ConversationViewNode | null
}

/** One registered view target over assembled nodes (structural). */
export interface ConversationViewDefinition<Node extends ConversationViewNode = ConversationViewNode, Snapshot = unknown> {
  readonly target: string
  create(): {
    readonly empty: Snapshot
    replace(input: { readonly nodes: readonly Node[] }): Snapshot
    apply(input: { readonly upserts: readonly Node[] }): Snapshot
  }
}

// ---------------------------------------------------------------------------
// The dsh presentation context a registrant receives (fr adapts it)
// ---------------------------------------------------------------------------

/** The registrant context: a slot registry the copied toolviews register into. */
export interface Context {
  readonly slots: {
    inject(key: 'tool.call.toolview', register: () => unknown): void
    register(
      entry: { readonly name: 'tool.call.toolview'; readonly key: string; readonly locale: string; readonly children?: unknown; readonly inject?: unknown },
      component: unknown,
    ): () => void
  }
  readonly uiConversation: {
    events: { register(definition: ConversationNodeDefinition<unknown>): void }
    views: { register(definition: ConversationViewDefinition): void }
    binding(sessionId: string): { target(name: string): HostObservable<unknown> }
  }
  get(service: string): unknown
  effect(register: () => void): void
}

// ---------------------------------------------------------------------------
// Task list items
// ---------------------------------------------------------------------------

export interface TodoItem {
  readonly content: string
  readonly status: 'pending' | 'in_progress' | 'completed'
}

// ---------------------------------------------------------------------------
// Attachments / images
// ---------------------------------------------------------------------------

export type AttachmentId = string & { readonly __brand: 'AttachmentId' }
export type ImageMediaType = 'image/png' | 'image/jpeg' | 'image/webp' | 'image/gif'

export interface ImageAttachmentRef {
  readonly attachmentId: AttachmentId
  readonly mediaType: ImageMediaType
  readonly bytes: number
  readonly width: number
  readonly height: number
  readonly name?: string
  readonly originalDimensions?: { readonly width: number; readonly height: number }
}

// ---------------------------------------------------------------------------
// User questions
// ---------------------------------------------------------------------------

export interface AskUserQuestionOption {
  readonly label: string
  readonly description?: string
}

export type AskUserQuestionIntent = {
  readonly kind: 'plan-review'
  readonly approve: string
  readonly callId?: string
}

export interface AskUserQuestionItem {
  readonly id: string
  readonly question: string
  readonly detail?: string
  readonly header?: string
  readonly options?: AskUserQuestionOption[]
  readonly multiSelect?: boolean
  readonly intent?: AskUserQuestionIntent
}

export interface AskUserQuestionAnswerItem {
  readonly id: string
  readonly selected: string[]
  readonly custom?: string
}

/** One settled ask_user_question call as its row read it. */
export interface UserQuestionRecord {
  readonly questions: readonly AskUserQuestionItem[]
  readonly answers: readonly AskUserQuestionAnswerItem[]
}

// ---------------------------------------------------------------------------
// Runtime helpers (copied faithfully from dsh)
// ---------------------------------------------------------------------------

function isWindowsStylePath(value: string): boolean {
  return /^[A-Za-z]:[/\\]/.test(value) || value.startsWith('\\\\')
}

/** Whether a path is absolute in either spelling the Host accepts. */
export function isAbsoluteWorkspacePath(path: string): boolean {
  return path.startsWith('/') || isWindowsStylePath(path)
}

/** Resolve a Workspace-relative path into the Host-facing spelling. */
export function resolveWorkspacePath(cwd: string | undefined, path: string): string {
  if (isAbsoluteWorkspacePath(path)) return path
  if (cwd === undefined || cwd === '') return path
  const separator = isWindowsStylePath(cwd) && cwd.includes('\\') ? '\\' : '/'
  const base = cwd.replace(/[/\\]+$/, '')
  const relative = path.replace(/^[/\\]+/, '')
  return `${base}${separator}${relative}`
}

/** Abbreviate a POSIX home directory for display. */
export function abbreviateHomePath(path: string, home?: string): string {
  if (home === undefined || home === '') return path
  if (isWindowsStylePath(path) || isWindowsStylePath(home)) return path
  const root = home.replace(/\/+$/, '')
  if (root === '' || root === '/') return path
  if (path.replace(/\/+$/, '') === root) return '~'
  if (path.startsWith(`${root}/`)) return `~${path.slice(root.length)}`
  return path
}

/** Strip the workspace root from a workspace-rooted absolute path (display only). */
export function relativizeToCwd(text: string, cwd: string | undefined): string {
  if (cwd === undefined || cwd === '') return text
  const root = cwd.replace(/[/\\]+$/, '')
  if (text.startsWith(`${root}/`) || text.startsWith(`${root}\\`)) return text.slice(root.length + 1)
  return text
}

type Omitted =
  | { readonly kind: 'none' }
  | { readonly kind: 'exact'; readonly count: number }
  | { readonly kind: 'unknown' }

function describeOmitted(omitted: Omitted, unit: 'bytes'): string {
  switch (omitted.kind) {
    case 'none':
      return ''
    case 'exact':
      return `Omitted ${String(omitted.count)} ${unit}.`
    case 'unknown':
      return `More ${unit} were omitted.`
  }
}

const SPILL_OPEN = '('
const SPILL_CLOSE = ')'
const SPILL_LOCATION = ' Full formatted result stored at: '
const SPILL_GUIDANCE_SEPARATOR = '. '
const SPILL_SEPARATOR = '\n\n'
const SPILL_EXACT_OMISSION = describeOmitted({ kind: 'exact', count: 0 }, 'bytes')
const SPILL_COUNT_OFFSET = SPILL_EXACT_OMISSION.indexOf('0')
const SPILL_COUNT_SUFFIX = SPILL_EXACT_OMISSION.slice(SPILL_COUNT_OFFSET + 1)

function isSpillOmission(text: string): boolean {
  let trimmed = text
  const imageNotice = / Omitted ([1-9][0-9]*) images\.$/.exec(trimmed)
  if (imageNotice !== null) {
    if (!Number.isSafeInteger(Number(imageNotice[1]))) return false
    trimmed = trimmed.slice(0, imageNotice.index)
  }
  if (trimmed === describeOmitted({ kind: 'none' }, 'bytes')
    || trimmed === describeOmitted({ kind: 'unknown' }, 'bytes')) return true
  const count = Number(trimmed.slice(SPILL_COUNT_OFFSET, trimmed.length - SPILL_COUNT_SUFFIX.length))
  return Number.isSafeInteger(count) && count >= 0
    && trimmed === describeOmitted({ kind: 'exact', count }, 'bytes')
}

/** Recognize a final spill-policy notice in persisted text. */
export function hasSpillNotice(text: string): boolean {
  if (!text.endsWith(SPILL_CLOSE)) return false
  let start = 0
  while (true) {
    const next = text.indexOf(`${SPILL_SEPARATOR}${SPILL_OPEN}`, start)
    const candidate = text.slice(start, next < 0 ? -SPILL_CLOSE.length : next)
    const location = candidate.indexOf(SPILL_LOCATION, SPILL_OPEN.length)
    if (candidate.startsWith(SPILL_OPEN) && location >= 0
      && isSpillOmission(candidate.slice(SPILL_OPEN.length, location))) {
      return text.indexOf(SPILL_GUIDANCE_SEPARATOR, start + location + SPILL_LOCATION.length) >= 0
    }
    if (next < 0) return false
    start = next + SPILL_SEPARATOR.length
  }
}
