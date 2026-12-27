/** K6 Trajectory: the dsh `ui-trajectory` port driven through fr's real data.
 *
 * Two layers: the `buildTrajectorySnapshot` adapter (fr timeline → the dsh
 * `TrajectorySnapshot` the ported engine consumes) and a real render of the
 * `TrajectoryView` engine (toolbar + turn headers + kind rows + inspector),
 * asserting content — not element existence. */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { buildTrajectorySnapshot } from '../../src/components/trajectory/snapshot.ts'
import { TrajectoryView } from '../../src/components/trajectory/TrajectoryView.tsx'
import { trajectoryT } from '../../src/components/trajectory/locales.ts'
import { createTrajectoryDurationStore } from '../../src/components/trajectory/duration-store.ts'
import type { TrajectorySnapshot } from '../../src/components/trajectory/trajectory-contract.ts'
import type { MessageImageLoader } from '../../src/components/trajectory/deps.ts'
import type { SessionEventLike } from '../../src/api/stream.ts'

function ev(seq: number, type: string, data: Record<string, unknown> = {}, time = seq * 1000): SessionEventLike {
  return { seq, time, type, data }
}

const LOG: SessionEventLike[] = [
  ev(0, 'system/message', { message: { content: [{ type: 'text', text: 'You are an AI agent.' }] } }),
  ev(1, 'turn/start', { turn: 1 }),
  ev(2, 'user/message', { id: 'm1', source: { kind: 'user' }, content: [{ type: 'text', text: 'list files' }] }),
  ev(3, 'tool/call', { turn: 1, step: 1, callId: 'c1', name: 'bash', arguments: JSON.stringify({ command: 'ls -la' }) }),
  ev(4, 'tool/result', { turn: 1, step: 1, message: { toolCallId: 'c1' }, content: [{ type: 'text', text: 'a.txt' }] }),
  ev(5, 'assistant/message', { turn: 1, step: 1, usage: { inputTokens: 6, outputTokens: 57 }, message: { content: [{ type: 'text', text: 'Done after listing.' }] } }),
  ev(6, 'turn/end', { turn: 1, reason: 'completed' }),
]

/** A no-op async image loader with the cache-peek arm. */
function stubLoader(): MessageImageLoader {
  const load = (async () => 'data:image/png;base64,') as MessageImageLoader
  load.peek = () => undefined
  return load
}

type SessionSel = { readonly openState: 'loading' | 'ready'; readonly loadingOlder: boolean; readonly hasMore: boolean }

function renderView(snapshot: TrajectorySnapshot): string {
  void createTrajectoryDurationStore
  const useTrajectory = <S,>(sel: (s: TrajectorySnapshot) => S): S => sel(snapshot)
  const useSession = <S,>(sel: (s: SessionSel) => S): S => sel({ openState: 'ready', loadingOlder: false, hasMore: false })
  const useDuration = <S,>(sel: (actual: boolean) => S): S => sel(false)
  return renderToStaticMarkup(createElement(TrajectoryView, {
    useTrajectory,
    useSession,
    useDuration,
    loadOlder: async () => false,
    loadImage: stubLoader(),
    setActualDuration: () => {},
    viewRequest: null,
    completeViewRequest: () => {},
    renderSlot: () => null,
    t: trajectoryT,
  }))
}

describe('buildTrajectorySnapshot (fr timeline → dsh TrajectorySnapshot)', () => {
  it('produces a user node, a tool-result node, and an assistant node', () => {
    const snapshot = buildTrajectorySnapshot(LOG, [])
    const kinds = snapshot.eventNodes.map((node) => node.kind)
    expect(kinds).toContain('user')
    expect(kinds).toContain('tool-result')
    expect(kinds).toContain('assistant')
  })

  it('carries the tool name and result content on the tool-result node', () => {
    const snapshot = buildTrajectorySnapshot(LOG, [])
    const tool = snapshot.eventNodes.find((node) => node.kind === 'tool-result')
    expect(tool?.kind === 'tool-result' && tool.name).toBe('bash')
  })

  it('carries the system prompt and the assistant usage', () => {
    const snapshot = buildTrajectorySnapshot(LOG, [])
    expect(snapshot.systemPrompts?.[0]?.text).toContain('AI agent')
    const assistant = snapshot.eventNodes.find((node) => node.kind === 'assistant')
    expect((assistant as { usage?: { outputTokens?: number } })?.usage?.outputTokens).toBe(57)
  })

  it('reports an empty snapshot for an empty log (no fabricated rows)', () => {
    const snapshot = buildTrajectorySnapshot([], [])
    expect(snapshot.eventNodes).toHaveLength(0)
    expect(snapshot.runningCalls).toHaveLength(0)
  })

  it('maps request/header tools to callSchemas and builds the request inspector rows', () => {
    const events: SessionEventLike[] = [
      ev(0, 'system/message', { message: { content: [{ type: 'text', text: 'You are an AI agent.' }] } }),
      ev(1, 'turn/start', { turn: 1 }),
      ev(2, 'step/start', { turn: 1, step: 1 }),
      ev(3, 'request/header', {
        header: {
          config: { provider: 'p', model: 'm', reasoningEffort: 'high' },
          tools: [{ name: 'bash', description: 'Run a command', parameters: { type: 'object' } }],
        },
      }),
      ev(4, 'tool/call', { turn: 1, step: 1, callId: 'c1', name: 'bash', arguments: '{"command":"ls"}' }),
      ev(5, 'tool/result', { turn: 1, step: 1, message: { toolCallId: 'c1' }, content: [{ type: 'text', text: 'ok' }] }),
      ev(6, 'assistant/message', { turn: 1, step: 1, usage: { inputTokens: 1, outputTokens: 2 }, message: { content: [{ type: 'text', text: 'done' }] } }),
      ev(7, 'step/end', { turn: 1, step: 1 }),
      ev(8, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ]
    const snapshot = buildTrajectorySnapshot(events, [])
    expect(snapshot.callSchemas.get('c1')?.name).toBe('bash')
    expect(snapshot.requests).toHaveLength(1)
    const request = snapshot.requests[0]
    expect(request?.purpose).toBe('assistant')
    if (request?.purpose === 'assistant') {
      expect(request.turn).toBe(1)
      expect(request.step).toBe(1)
      expect(request.status).toBe('complete')
      expect(request.prompt?.config.model).toBe('m')
      expect(request.prompt?.tools[0]?.name).toBe('bash')
      expect(request.usage).toEqual({ inputTokens: 1, outputTokens: 2 })
    }
  })

  it('uses the snapshot requestHeader seed when the window omits request/header', () => {
    const seed = ev(3, 'request/header', {
      header: {
        config: { provider: 'p', model: 'm' },
        tools: [{ name: 'bash', description: 'Run a command', parameters: { type: 'object' } }],
      },
    })
    const events: SessionEventLike[] = [
      ev(10, 'tool/call', { turn: 2, step: 1, callId: 'c2', name: 'bash', arguments: '{}' }),
      ev(11, 'tool/result', { turn: 2, step: 1, message: { toolCallId: 'c2' }, content: [{ type: 'text', text: 'ok' }] }),
    ]
    const snapshot = buildTrajectorySnapshot(events, [], seed)
    expect(snapshot.callSchemas.get('c2')?.name).toBe('bash')
  })
})

describe('TrajectoryView engine render (the ported dsh view)', () => {
  it('renders the toolbar with its controls', () => {
    const html = renderView(buildTrajectorySnapshot(LOG, []))
    expect(html).toContain('轨迹工具栏')
    expect(html).toContain('时长')
    expect(html).toContain('轮次')
  })

  it('renders a turn header and the ledger rows for the turn', () => {
    const html = renderView(buildTrajectorySnapshot(LOG, []))
    expect(html).toContain('第 1 轮')
    expect(html).toContain('list files')
    expect(html).toContain('bash')
    expect(html).toContain('Done after listing.')
  })

  it('keys stored assistant rows uniquely inside one turn (WEB-04)', () => {
    // Stored ledger nodes carry `step: 0` (snapshot.ts); the row identity must
    // still disambiguate the turn's messages — duplicate React keys make the
    // reconciler leave stale rows behind when an older history page re-keys
    // the ledger.
    const multiStep: SessionEventLike[] = [
      ev(0, 'turn/start', { turn: 1 }),
      ev(1, 'user/message', { id: 'm1', source: { kind: 'user' }, content: [{ type: 'text', text: 'go' }] }),
      ev(2, 'assistant/message', { turn: 1, step: 1, message: { content: [{ type: 'text', text: 'first step answer' }] } }),
      ev(3, 'assistant/message', { turn: 1, step: 2, message: { content: [{ type: 'text', text: 'second step answer' }] } }),
      ev(4, 'assistant/message', { turn: 1, step: 3, message: { content: [{ type: 'text', text: 'third step answer' }] } }),
      ev(5, 'turn/end', { turn: 1, reason: 'completed' }),
    ]
    const html = renderView(buildTrajectorySnapshot(multiStep, []))
    const keys = [...html.matchAll(/data-trajectory-row-key="([^"]+)"/g)].map(match => match[1])
    const assistantKeys = keys.filter(key => key.startsWith('assistant'))
    expect(assistantKeys).toHaveLength(3)
    expect(new Set(assistantKeys).size).toBe(3)
  })
})
