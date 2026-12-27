/** fr → dsh Trajectory snapshot adapter.
 *
 * The dsh `ui-trajectory` engine (TrajectoryView / TrajectoryTable /
 * TrajectoryTimeline / layout / search / virtualizer) is ported verbatim and
 * consumes a `TrajectorySnapshot`: the finalized `ConversationNode[]` the
 * conversation engine would publish, plus the request inspector's `requests`
 * and `systemPrompts`. fr records the same durable `request/header` /
 * `step/start` / `step/end` / `assistant/message` events, so this adapter
 * builds both the timeline rows (`deriveTimeline`) and the request inspector
 * (`requests`, `callSchemas`) from the real log.
 *
 * What stays honestly absent: `eventLocations` — fr carries no separate
 * placement map (the layout reads locations only for steering placement,
 * which falls through safely to turn/partial when absent).
 */

import {
  deriveTimeline,
  type TimelineNode,
  type UsageTotals,
} from '../timeline.ts'
import type {
  AssistantBlock, AssistantMessageNode, AssistantRequestConfig, CompactionSummaryNode,
  ContentBlock, ContextMessageNode, ConversationNode, ConversationPromptSnapshot,
  ContextProducerView, ModelRetryNode, PartialAssistant, RequestView, RunningToolCall,
  SteeringMessageNode, SystemPromptNode, ToolResultNode, ToolSchema, TurnErrorNode,
  TurnMaxTokensNode, UserMessageNode, CommandNode, AssistantTiming,
} from './deps.ts'
import type { TrajectorySnapshot } from './trajectory-contract.ts'
import type { SessionEventLike, AssistantStreamFrame } from '../../api/stream.ts'

/** fr's assistant-step blocks are structurally the dsh assistant-block union
 * (the port mirrors `dsh-client-ui-conversation`); the cast crosses the module
 * identity boundary, not a shape difference. */
function assistantBlocks(blocks: readonly import('../AssistantMarkdown.tsx').AssistantBlock[]): readonly AssistantBlock[] {
  return blocks as readonly AssistantBlock[]
}

/** The timing a settled assistant step can report: only the completed time is
 * recorded; step-start and first-token are absent (fr records neither), so the
 * inspector shows duration/throughput unavailable rather than a fabricated 0. */
function assistantTiming(node: { time: number }): AssistantTiming {
  return { stepStartTime: null, firstTokenTime: null, completedTime: node.time }
}

/** Map one fr context/trigger node's source to the dsh producer view. */
function producerOf(source: Readonly<Record<string, unknown>> | undefined): ContextProducerView {
  const kind = typeof source?.kind === 'string' ? source.kind : undefined
  return { role: 'inject', label: kind ?? null }
}

/** Convert one fr timeline node to a dsh conversation node (or undefined for
 * node kinds the trajectory survives without: turn-process/turn-tail/unknown,
 * which are fold artifacts the table re-derives from the rows themselves). */
function conversationNodeOf(node: TimelineNode, ambientTurn: number | undefined): ConversationNode | undefined {
  // The row's ambient turn (turn/start..turn/end) is the truthful bucket for a
  // node whose own payload may omit `turn` (a user/assistant message carries no
  // turn on the wire); fall back to it before the 0 sentinel.
  const turn = ambientTurn ?? 0
  switch (node.kind) {
    case 'user':
      return { kind: 'user', seq: node.seq, time: node.time, content: [{ type: 'text', text: node.text }], source: { kind: 'user' } } satisfies UserMessageNode
    case 'steering':
      return { kind: 'steering', messageId: `s:${String(node.seq)}`, seq: node.seq, time: node.time, content: [{ type: 'text', text: node.text }], source: { kind: 'user' } } satisfies SteeringMessageNode
    case 'context':
      return {
        kind: 'context', seq: node.seq, time: node.time,
        content: node.content as readonly ContentBlock[],
        source: node.source, producer: producerOf(node.source), form: null,
      } satisfies ContextMessageNode
    case 'turn-trigger':
      return {
        kind: 'context', seq: node.seq, time: node.time,
        content: node.content as readonly ContentBlock[],
        source: node.source, producer: { role: 'inject', label: 'turn-trigger' }, form: 'notice',
      } satisfies ContextMessageNode
    case 'assistant-step':
      return {
        kind: 'assistant', seq: node.seq, time: node.time, turn: node.turn ?? turn, step: 0,
        blocks: assistantBlocks(node.blocks), usage: node.usage, timing: assistantTiming(node),
        ...(node.messageId === undefined ? {} : { messageId: node.messageId }),
      } satisfies AssistantMessageNode
    case 'tool': {
      const block = node.block
      // A settled call becomes a tool-result node; a running call rides runningCalls.
      if ('kind' in block && block.kind === 'tool-result') return block as unknown as ToolResultNode
      return undefined
    }
    case 'command':
      return {
        kind: 'command', seq: node.seq, time: node.time, commandId: `cmd:${String(node.seq)}`,
        name: node.name, args: node.args,
        outcome: node.outcome === undefined ? null : { kind: node.outcome === 'error' ? 'error' : 'success', text: node.outcome },
      } satisfies CommandNode
    case 'compaction':
    case 'manual-compaction':
      return {
        kind: 'compaction', seq: node.seq, time: node.time, summary: node.summary,
        summaryEventSeq: node.seq, shadowedItemCount: 'shadowedItemCount' in node ? node.shadowedItemCount : null,
        shadowedTokenCount: 'shadowedTokenCount' in node ? node.shadowedTokenCount : null,
      } satisfies CompactionSummaryNode
    case 'turn-error':
      return { kind: 'turn-error', seq: node.seq, time: node.time, turn: node.turn ?? turn, step: 0, message: node.message, ...(node.code === undefined ? {} : { code: node.code }) } satisfies TurnErrorNode
    case 'turn-max-tokens':
      return { kind: 'turn-max-tokens', seq: node.seq, time: node.time, turn: node.turn ?? turn, step: 0 } satisfies TurnMaxTokensNode
    case 'model-retry':
      return { ...node, kind: 'model-retry' } as ModelRetryNode
    default:
      return undefined
  }
}

/** Read the running (unsettled) tool calls: a fr `tool` row whose block is a
 * StartedToolCall (phase 'start'). The settled ones already carry tool-result
 * nodes above. */
function runningCallsOf(nodes: readonly TimelineNode[]): readonly RunningToolCall[] {
  const calls: RunningToolCall[] = []
  for (const node of nodes) {
    if (node.kind !== 'tool') continue
    const block = node.block
    if ('kind' in block) continue // settled tool-result
    calls.push(block as unknown as RunningToolCall)
  }
  return calls
}

function systemPromptsOf(nodes: readonly TimelineNode[]): readonly SystemPromptNode[] {
  const prompts: SystemPromptNode[] = []
  for (const node of nodes) {
    if (node.kind !== 'system-prompt') continue
    prompts.push({ seq: node.seq, time: node.time, turn: 0, step: 0, text: node.text, update: node.update })
  }
  return prompts
}

function asRecord(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as Record<string, unknown>
    : {}
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' ? value : undefined
}

function num(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}

function textOfContent(value: unknown): string {
  if (!Array.isArray(value)) return ''
  return value.map((block) => {
    const record = asRecord(block)
    return record.type === 'text' && typeof record.text === 'string' ? record.text : ''
  }).join('')
}

function requestConfigOf(header: Record<string, unknown>): AssistantRequestConfig {
  const config = asRecord(header.config)
  const provider = str(config.provider) ?? ''
  const model = str(config.model) ?? ''
  const reasoningEffort = str(config.reasoningEffort)
  return {
    provider,
    model,
    ...(reasoningEffort === undefined ? {} : { reasoningEffort }),
  }
}

function toolsOf(header: Record<string, unknown>): readonly ToolSchema[] {
  const tools = header.tools
  if (!Array.isArray(tools)) return []
  const out: ToolSchema[] = []
  for (const tool of tools) {
    const record = asRecord(tool)
    const name = str(record.name)
    const description = str(record.description)
    const parameters = asRecord(record.parameters)
    if (name === undefined || description === undefined) continue
    out.push({ name, description, parameters })
  }
  return out
}

function promptOf(header: Record<string, unknown>, system: string): ConversationPromptSnapshot {
  return { config: requestConfigOf(header), system, tools: toolsOf(header) }
}

/** Map each tool call id to the schema declared by the latest request/header
 * before the call (the dsh `captureSchemas` over the request header's tools).
 * A windowed snapshot can start mid-session and omit the initial header, so
 * the snapshot's `requestHeader` seed seeds the tool table first. */
function callSchemasOf(
  events: readonly SessionEventLike[],
  requestHeader?: SessionEventLike,
): ReadonlyMap<string, ToolSchema> {
  const schemas = new Map<string, ToolSchema>()
  let tools = new Map<string, ToolSchema>()
  if (requestHeader !== undefined) {
    const data = asRecord(requestHeader.data)
    tools = new Map(toolsOf(asRecord(data.header)).map(tool => [tool.name, tool]))
  }
  for (const event of events) {
    const data = asRecord(event.data)
    if (event.type === 'request/header') {
      tools = new Map(toolsOf(asRecord(data.header)).map(tool => [tool.name, tool]))
      continue
    }
    if (event.type === 'tool/call') {
      const callId = str(data.callId)
      const name = str(data.name)
      const schema = name === undefined ? undefined : tools.get(name)
      if (callId !== undefined && schema !== undefined) schemas.set(callId, schema)
      continue
    }
    if (event.type === 'tool/ptc-dispatch' || event.type === 'tool/ptc-dispatch-start') {
      const callId = str(data.subCallId)
      const name = str(data.name)
      const schema = name === undefined ? undefined : tools.get(name)
      if (callId !== undefined && schema !== undefined) schemas.set(callId, schema)
    }
  }
  return schemas
}

interface MutableRequest {
  purpose: 'assistant'
  turn: number
  step: number
  startSeq: number
  startedAt: number
  completedAt: number | null
  status: 'running' | 'complete' | 'error'
  error?: string
  requestConfig?: AssistantRequestConfig
  prompt?: ConversationPromptSnapshot
  usage?: unknown
  resultSeq?: number
}

/** Build the request inspector rows from the durable step/header/message
 * events (the dsh request-inspection snapshot's assistant requests). */
function requestsOf(events: readonly SessionEventLike[]): readonly RequestView[] {
  const requests: MutableRequest[] = []
  const byStep = new Map<string, MutableRequest>()
  let system = ''
  let header: Record<string, unknown> | undefined
  for (const event of events) {
    const data = asRecord(event.data)
    if (event.type === 'system/message') {
      const text = textOfContent(asRecord(data.message).content)
      if (text !== '') system = text
      continue
    }
    if (event.type === 'request/header') {
      header = asRecord(data.header)
      // A header may land after the step/start that opened the request
      // (the real log order varies): attach it to the latest running
      // request that has no prompt yet.
      for (let index = requests.length - 1; index >= 0; index -= 1) {
        const request = requests[index]
        if (request === undefined || request.status !== 'running') continue
        if (request.prompt === undefined) {
          request.requestConfig = requestConfigOf(header)
          request.prompt = promptOf(header, system)
        }
        break
      }
      continue
    }
    if (event.type === 'step/start') {
      const turn = num(data.turn)
      const step = num(data.step)
      if (turn === undefined || step === undefined) continue
      const request: MutableRequest = {
        purpose: 'assistant',
        turn,
        step,
        startSeq: event.seq,
        startedAt: event.time,
        completedAt: null,
        status: 'running',
        ...(header === undefined ? {} : {
          requestConfig: requestConfigOf(header),
          prompt: promptOf(header, system),
        }),
      }
      requests.push(request)
      byStep.set(`${String(turn)}:${String(step)}`, request)
      continue
    }
    if (event.type === 'assistant/message') {
      const turn = num(data.turn)
      const step = num(data.step)
      if (turn === undefined || step === undefined) continue
      const key = `${String(turn)}:${String(step)}`
      let request = byStep.get(key)
      if (request === undefined) {
        request = {
          purpose: 'assistant',
          turn,
          step,
          startSeq: event.seq,
          startedAt: event.time,
          completedAt: null,
          status: 'running',
          ...(header === undefined ? {} : {
            requestConfig: requestConfigOf(header),
            prompt: promptOf(header, system),
          }),
        }
        requests.push(request)
        byStep.set(key, request)
      }
      request.completedAt = event.time
      request.status = 'complete'
      request.usage = data.usage
      request.resultSeq = event.seq
      continue
    }
    if (event.type === 'step/end') {
      const turn = num(data.turn)
      const step = num(data.step)
      if (turn === undefined || step === undefined) continue
      const request = byStep.get(`${String(turn)}:${String(step)}`)
      if (request === undefined) continue
      if (request.completedAt === null) request.completedAt = event.time
      if (request.status === 'running') request.status = 'complete'
    }
  }
  return requests
}

/** Build the dsh TrajectorySnapshot from one session's events + live frames. */
export function buildTrajectorySnapshot(
  events: readonly SessionEventLike[],
  frames: readonly AssistantStreamFrame[],
  requestHeader?: SessionEventLike,
): TrajectorySnapshot {
  const rows = deriveTimeline(events, frames)
  const nodes: ConversationNode[] = []
  const raw: TimelineNode[] = []
  for (const row of rows) {
    raw.push(row.node)
    const converted = conversationNodeOf(row.node, row.turn)
    if (converted !== undefined) nodes.push(converted)
  }
  // A still-running assistant step (streaming) is the partial the timeline view
  // paints; fr's deriveTimeline folds live frames into a running assistant-step,
  // which the table renders as a settled node until the next frame. Keep null:
  // the streaming cells already ride the event rows, and a fabricated partial
  // would duplicate them.
  const partial: PartialAssistant | null = null
  return {
    eventNodes: nodes,
    eventLocations: new Map(),
    requests: requestsOf(events),
    callSchemas: callSchemasOf(events, requestHeader),
    partial,
    runningCalls: runningCallsOf(raw),
    systemPrompts: systemPromptsOf(raw),
  }
}

/** The empty snapshot for a session with no recorded events (the dsh
 * `EMPTY_TRAJECTORY_SNAPSHOT`). */
export const EMPTY_TRAJECTORY: TrajectorySnapshot = {
  eventNodes: [],
  eventLocations: new Map(),
  requests: [],
  callSchemas: new Map(),
  partial: null,
  runningCalls: [],
}

/** Re-export the usage shape the view reads for completeness. */
export type { UsageTotals }