/** Local mirror of the external `@deepseek-ai/*` types the ported Trajectory
 * layer imports. The copied sources keep their dsh lines; this module supplies
 * the symbols those lines name, re-homed onto fr's data model.
 *
 * Provenance:
 * - Content/attachment/llm types mirror `dsh-llm/types` + `dsh-attachment/types`
 *   (the wire shapes fr's `fr-wire` already carries: text/reasoning/image/file/
 *   tool-call blocks, the durable attachment refs).
 * - Conversation node types mirror `dsh-client-ui-conversation/client`
 *   `contract/{records,request-inspection,context-producer,conversation}.ts`
 *   (the finalized node union the trajectory layout folds, plus the request
 *   inspector records it reads).
 * - `PartialArguments` is fr's `timeline.ts` argument view family (the fields a
 *   tool row reads); the dsh class adds streaming growth fr's settled rows never
 *   need, so this is the read-only subset the copied cards call.
 * - Slot/locale seat types (`InjectFace`, `PropsLocale`, …) and the engine-only
 *   `ConversationLocation`/`ConversationNodeContext` are narrowed to what the
 *   render path reads; fr supplies no event locations, so those branches stay
 *   inert at runtime (`eventLocations` is always an empty map). */

import type { ReactNode } from 'react'

// ---------------------------------------------------------------------------
// LLM content blocks (dsh `dsh-llm/types`)
// ---------------------------------------------------------------------------

/** Durable image reference (`dsh-attachment` `ImageAttachmentRef`). */
export interface ImageAttachmentRef {
  readonly attachmentId: string
  readonly mediaType: 'image/png' | 'image/jpeg' | 'image/webp' | 'image/gif'
  readonly bytes: number
  readonly width: number
  readonly height: number
  readonly name?: string
}

/** Durable verbatim file reference (`dsh-attachment` `FileAttachmentRef`). */
export interface FileAttachmentRef {
  readonly attachmentId: string
  readonly name: string
  readonly bytes: number
}

export interface TextBlock {
  readonly type: 'text'
  readonly text: string
}

export interface ReasoningBlock {
  readonly type: 'reasoning'
  readonly text: string
}

export interface ImageBlock {
  readonly type: 'image'
  readonly attachment: ImageAttachmentRef
  readonly offloaded?: true
}

export interface FileBlock {
  readonly type: 'file'
  readonly attachment: FileAttachmentRef
}

export interface ToolCallContentBlock {
  readonly type: 'tool-call'
  readonly id: string
  readonly name: string
  readonly arguments: string
}

export interface ToolAdditionBlock {
  readonly type: 'tool-addition'
  readonly toolName: string
  readonly tool?: never
}

export interface ToolRemovalBlock {
  readonly type: 'tool-removal'
  readonly toolName: string
}

/** Merge-extensible content block (unknown `type`s fall through as `other`). */
export type ContentBlock =
  | TextBlock
  | ReasoningBlock
  | ImageBlock
  | FileBlock
  | ToolCallContentBlock
  | ToolAdditionBlock
  | ToolRemovalBlock

/** Model-visible tool schema (`dsh-llm/types` `ToolSchema`). */
export interface ToolSchema {
  readonly deferLoading?: true
  readonly name: string
  readonly description: string
  readonly parameters: Record<string, unknown>
}

// ---------------------------------------------------------------------------
// Argument view (dsh `dsh-util-values` `PartialArguments`, the read subset)
// ---------------------------------------------------------------------------

/** Top-level argument field reader (the `PartialArguments` methods cards call). */
export interface PartialArguments {
  has(key: string): boolean
  complete(key: string): boolean
  text(key: string): string | undefined
  stringLength(key: string, options?: { readonly step?: number; readonly offset?: number }): number | undefined
}

// ---------------------------------------------------------------------------
// Streaming (dsh `dsh-llm` stream chunks; fr's assistant-stream frame payload)
// ---------------------------------------------------------------------------

export type StreamChunk =
  | { readonly type: 'text-delta'; readonly text: string }
  | { readonly type: 'reasoning-delta'; readonly text: string }
  | { readonly type: 'tool-call-delta'; readonly argumentsDelta: string; readonly name?: string }
  | { readonly type: string; readonly [key: string]: unknown }

// ---------------------------------------------------------------------------
// Conversation nodes (dsh `dsh-client-ui-conversation/client` contract)
// ---------------------------------------------------------------------------

export type AssistantRequestConfig = {
  provider: string
  model: string
  purpose?: string
  thinking?: string
  reasoningEffort?: string
  temperature?: number
  maxTokens?: number
  stop?: readonly string[]
}

export interface AssistantProviderMetadataView {
  readonly provider: string
  readonly model: string
}

export type AssistantBlock =
  | { kind: 'text'; text: string }
  | { kind: 'reasoning'; text: string }
  | { kind: 'image'; attachment: ImageAttachmentRef }
  | { kind: 'tool-call'; callId: string; name: string; argsRaw: string }
  | { kind: 'other'; block: unknown }

export type ContextRole = 'inject' | 'recall'

export interface ContextProducerView {
  readonly role: ContextRole
  readonly label: string | null
}

export type KnownContextForm = 'instructions' | 'catalog' | 'snapshot' | 'notice' | 'relay' | 'recall'

export interface UserMessageNode {
  readonly kind: 'user'
  readonly seq: number
  readonly time: number
  readonly content: readonly ContentBlock[]
  readonly source: unknown
}

export interface AssistantTiming {
  readonly stepStartTime: number | null
  readonly firstTokenTime: number | null
  readonly completedTime: number
}

export interface AssistantMessageNode {
  readonly kind: 'assistant'
  readonly seq: number
  readonly messageId?: string
  readonly time: number
  readonly turn: number
  readonly step: number
  readonly blocks: readonly AssistantBlock[]
  readonly usage?: unknown
  readonly providerMetadata?: AssistantProviderMetadataView
  readonly requestConfig?: AssistantRequestConfig
  readonly timing?: AssistantTiming
  readonly interrupted?: true
}

export interface SteeringMessageNode {
  readonly kind: 'steering'
  readonly messageId: string
  readonly seq: number
  readonly time: number
  readonly content: readonly ContentBlock[]
  readonly source: unknown
}

export interface ContextMessageNode {
  readonly kind: 'context'
  readonly seq: number
  readonly time: number
  readonly content: readonly ContentBlock[]
  readonly source: unknown
  readonly producer: ContextProducerView
  readonly form: KnownContextForm | null
}

export interface ModelRetryNode {
  readonly kind: 'model-retry'
  readonly seq: number
  readonly time: number
  readonly retryState: 'scheduled' | 'started' | 'cancelled'
  readonly [key: string]: unknown
}

export interface TurnErrorNode {
  readonly kind: 'turn-error'
  readonly seq: number
  readonly time: number
  readonly turn: number
  readonly step: number
  readonly message: string
  readonly code?: string
}

export interface TurnMaxTokensNode {
  readonly kind: 'turn-max-tokens'
  readonly seq: number
  readonly time: number
  readonly turn: number
  readonly step: number
}

export type ToolArgs = PartialArguments

export interface ToolResultNode {
  readonly kind: 'tool-result'
  readonly seq: number
  readonly time: number
  readonly callId: string
  readonly parentCallId?: string
  readonly name: string
  readonly args: ToolArgs
  readonly call: { readonly name: string; readonly argsRaw: string } | null
  readonly callTime: number | null
  readonly content: readonly ContentBlock[]
  readonly isError: boolean
  readonly error?: { readonly name: string; readonly code: string; readonly reason?: string }
  readonly meta?: unknown
  readonly subCalls: readonly ToolCallBlock[]
}

export interface CompactionSummaryNode {
  readonly kind: 'compaction'
  readonly seq: number
  readonly time: number
  readonly summary: string | null
  readonly summaryEventSeq: number | null
  readonly shadowedItemCount: number | null
  readonly shadowedTokenCount: number | null
}

export interface UnknownSurfaceNode {
  readonly kind: 'unknown'
  readonly seq: number
  readonly time: number
  readonly type: string
  readonly data: unknown
}

export interface CommandNode {
  readonly kind: 'command'
  readonly seq: number
  readonly time: number
  readonly commandId: string
  readonly name: string | null
  readonly args: string | null
  readonly outcome: { readonly kind: 'success' | 'error'; readonly text?: string; readonly sourceEventSeq?: number } | null
}

export type ConversationNode =
  | UserMessageNode
  | AssistantMessageNode
  | SteeringMessageNode
  | ContextMessageNode
  | ModelRetryNode
  | TurnErrorNode
  | TurnMaxTokensNode
  | ToolResultNode
  | CommandNode
  | CompactionSummaryNode
  | UnknownSurfaceNode

interface ToolCallHead {
  readonly callId: string
  readonly parentCallId?: string
  readonly name: string
  readonly turn: number
  readonly step: number
  readonly time: number
  readonly subCalls: readonly ToolCallBlock[]
  readonly args: ToolArgs
}

export interface PreparingToolCall extends ToolCallHead {
  readonly phase: 'preparing'
}

export interface StartedToolCall extends ToolCallHead {
  readonly phase: 'start'
  readonly argsRaw: string
}

export type RunningToolCall = PreparingToolCall | StartedToolCall
export type ToolCallBlock = RunningToolCall | ToolResultNode

export interface PartialAssistant {
  readonly turn: number
  readonly step: number
  readonly blocks: readonly AssistantBlock[]
}

// ---------------------------------------------------------------------------
// Request inspection (dsh `dsh-client-ui-conversation/client` request-inspection)
// ---------------------------------------------------------------------------

export interface ConversationPromptSnapshot {
  readonly config: AssistantRequestConfig
  readonly system: string
  readonly tools: readonly ToolSchema[]
}

export interface SystemPromptNode {
  readonly seq: number
  readonly time: number
  readonly turn: number
  readonly step: number
  readonly text: string
  readonly update: boolean
}

export interface RequestPromptChange {
  readonly seq: number
  readonly time: number
  readonly kind: 'initial' | 'system' | 'tools' | 'system-and-tools'
  readonly previous?: ConversationPromptSnapshot
}

interface RequestViewBase {
  readonly startSeq: number
  readonly startedAt: number
  readonly completedAt: number | null
  readonly status: 'running' | 'complete' | 'error'
  readonly error?: string
  readonly errorCode?: string
  readonly providerMetadata?: AssistantProviderMetadataView
  readonly requestConfig?: AssistantRequestConfig
  readonly usage?: unknown
  readonly resultSeq?: number
}

export interface AssistantRequestView extends RequestViewBase {
  readonly purpose: 'assistant'
  readonly turn: number
  readonly step: number
  readonly prompt?: ConversationPromptSnapshot
  readonly promptChange?: RequestPromptChange
  readonly retry?: number
  readonly maxRetries?: number
  readonly retryDelayMs?: number
}

export interface CompactionRequestView extends RequestViewBase {
  readonly purpose: 'compaction'
  readonly turn: number | null
  readonly step: 0
  readonly replacementSeq?: number
  readonly summary?: readonly ContentBlock[]
  readonly rawOutput?: readonly ContentBlock[]
}

export type RequestView = AssistantRequestView | CompactionRequestView

export interface RequestInspectionSnapshot {
  readonly requests: readonly RequestView[]
  readonly callSchemas: ReadonlyMap<string, ToolSchema>
}

// ---------------------------------------------------------------------------
// Engine-shaped placement (dsh conversation engine; fr supplies none at runtime)
// ---------------------------------------------------------------------------

/** Narrowed placement the trajectory layout reads; fr passes no locations, so
 * only `undefined` ever arrives and the `step`/`turn` arms stay type-only. */
export type ConversationLocation =
  | { readonly kind: 'session' }
  | { readonly kind: 'unresolved' }
  | { readonly kind: 'turn'; readonly turn: { readonly turn: number } }
  | { readonly kind: 'step'; readonly turn: { readonly turn: number }; readonly step: { readonly step: number } }

/** View node identity returned by a Definition (read: `kind`/`target`/`data`). */
export interface ConversationViewNode {
  readonly key: string
  readonly kind: string
  readonly id: string
  readonly target: string
  readonly data: unknown
}

/** Assembled-context view the engine hands a Definition (`state`/`start`/`matches`). */
export interface ConversationNodeContext<State = unknown> {
  readonly key: string
  readonly kind: string
  readonly id: string
  readonly matches: readonly unknown[]
  readonly start: { readonly event: unknown; readonly location: ConversationLocation } | undefined
  readonly state: State | undefined
  readonly current: ReadonlyMap<string, ConversationViewNode | null>
}

// ---------------------------------------------------------------------------
// Runtime / slot seats (dsh `dsh-client-ui-slots` + conversation slot props)
// ---------------------------------------------------------------------------

/** Durable image loader with an optional synchronous cache read. */
export type MessageImageLoader = ((attachment: ImageAttachmentRef) => Promise<string>) & {
  peek?: (attachment: ImageAttachmentRef) => string | undefined
}

/** Durable reference or submission-echo preview in source order. */
export type MessageImageSource =
  | { readonly attachment: ImageAttachmentRef; readonly label?: string }
  | { readonly preview: { readonly url?: string; readonly name?: string; readonly width?: number; readonly height?: number } }

/** Message image group handed to the optional attachment presentation. */
export interface MessageImagesOwnerProps {
  readonly images: readonly MessageImageSource[]
  readonly loadImage: MessageImageLoader
  readonly align: 'start' | 'end'
  readonly compact?: boolean
  readonly thumbnail?: boolean
}

export interface InjectFace<Face> {
  readonly injected: Face
}

export type SnapshotSelectorHook<T> = <S>(sel: (s: T) => S, eq?: (a: S, b: S) => boolean) => S

export type TranslateNS = (key: string, params?: Readonly<Record<string, string | number>>) => string

export interface PropsLocale {
  readonly t: (key: string, params?: Readonly<Record<string, string | number>>) => string
}

export interface PropsRenderSlots<Names extends string> {
  readonly renderSlot: (name: Names, owner: MessageImagesOwnerProps, options?: { readonly entryKey?: string; readonly fallback?: ReactNode }) => ReactNode
}

/** The framework runtime share a Conversation View receives (fr binds the
 * used members: the locale seat, the session/trajectory selectors, and the
 * duration store). */
export interface ConvViewProps {
  readonly t: TranslateNS
}