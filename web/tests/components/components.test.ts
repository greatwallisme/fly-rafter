/** Component behavior pins (W1-e-3, vitest; the web gate owns the TS face).
 *
 * The web toolchain carries no DOM environment (W1-e-1 judgment: no jsdom
 * dependency), so render assertions run through `react-dom/server`
 * `renderToStaticMarkup` (real React output, node-runnable) and interaction
 * semantics run through the store and handler faces the components call.
 * Transport behavior rides the shared fake doubles.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  createSessionApi,
  createSessionStreams,
  createWebConnectionRpc,
  routeOf,
  EventRoute,
  FORWARDED_EVENT_TABLE,
  registryCoversDshWhitelist,
  ForwardedEventRegistry,
} from '../../src/api/index.ts'
import { AppStore, emptyTimeline } from '../../src/state/app-store.ts'
import { displayTitleOf, dotClass, WATERMARK_BASE, relativeTime, workspaceTitleOf } from '../../src/components/presentation.ts'
import { SessionList } from '../../src/components/SessionList.tsx'
import { ChatFlow } from '../../src/components/ChatFlow.tsx'
import { ApprovalSeat } from '../../src/components/approval/ApprovalSeat.tsx'
import { Composer } from '../../src/components/Composer.tsx'
import { fakeFetch, jsonResponse, type RecordedCall } from '../transport/doubles.ts'

/** The server-response envelope for one recorded unary call. */
function okEnvelope(call: RecordedCall, value: unknown): Response {
  const request = JSON.parse(call.init.body as string) as { rpcId: string }
  return jsonResponse({ type: 'server-response', rpcId: request.rpcId, result: { ok: true, value } })
}

const ROWS = [
  { sessionId: 's1', updatedAt: 1000, agentAvailable: false, running: true, blank: false, cwd: '/home/u/fly-rafter' },
  { sessionId: 's2', updatedAt: 900, agentAvailable: false, running: false, blank: false, cwd: '/home/u/fly-rafter' },
] as const

/** The component props SessionList needs (node-inert callbacks). */
function listProps(rows: readonly unknown[], overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    rows,
    selectedId: 's1',
    error: undefined,
    onSelect: () => {},
    onSearch: undefined,
    now: () => 1000,
    ...overrides,
  }
}

describe('session api face', () => {
  it('wraps every call in the {args} envelope and posts the route slice', async () => {
    const { impl, calls } = fakeFetch([
      (call) => okEnvelope(call, { items: [...ROWS] }),
      (call) => okEnvelope(call, { sessionId: 'new-1' }),
      (call) => okEnvelope(call, { accepted: true }),
      (call) => okEnvelope(call, {}),
    ])
    const rpc = createWebConnectionRpc(impl)
    const api = createSessionApi(rpc)
    const listed = await api.list()
    expect(listed.items.map((row) => row.sessionId)).toEqual(['s1', 's2'])
    await api.create({ cwd: '/w' })
    await api.prompt({
      requestId: 'r-1', sessionId: 's1', mode: 'queue',
      content: [{ type: 'text', text: 'hello' }], clientTimeZone: 'Asia/Shanghai',
    })
    await api.cancel({ sessionId: 's1' })
    expect(calls.map((call) => call.route)).toEqual([
      'api/session/list', 'api/session/create', 'api/session/prompt', 'api/session/cancel',
    ])
    const prompt = JSON.parse(calls[2].init.body as string) as {
      payload: { args: { requestId: string, mode: string, clientTimeZone: string } }
    }
    expect(prompt.payload.args.mode).toBe('queue')
    expect(prompt.payload.args.requestId).toBe('r-1')
    expect(prompt.payload.args.clientTimeZone).toBe('Asia/Shanghai')
  })

  it('raises the backend failure triple verbatim (no fabricated success)', async () => {
    const { impl } = fakeFetch([
      (call) => {
        const request = JSON.parse(call.init.body as string) as { rpcId: string }
        return jsonResponse({
          type: 'server-response',
          rpcId: request.rpcId,
          result: { ok: false, error: { code: 'session/agent-busy', message: 'prompt rejected', details: {} } },
        })
      },
    ])
    const api = createSessionApi(createWebConnectionRpc(impl))
    await expect(api.prompt({
      requestId: 'r', sessionId: 's1', mode: 'queue', content: [{ type: 'text', text: 'x' }],
    })).rejects.toMatchObject({ code: 'session/agent-busy', message: 'prompt rejected' })
  })
})

describe('timeline stream face', () => {
  it('parses the snapshot and appends event and assistant frames in order', async () => {
    const snapshot = {
      type: 'snapshot',
      header: { id: 's1' },
      cursor: 2,
      records: [
        { type: 'event', event: { seq: 0, time: 1, type: 'user/message', content: [{ type: 'text', text: 'hi' }] } },
        { type: 'event', event: { seq: 1, time: 2, type: 'assistant/message', content: [{ type: 'text', text: 'yo' }] } },
      ],
      hasMore: true,
      projections: { asOfSeq: 2, values: {} },
    }
    const mux = {
      open: async function * (endpoint: string, payload: unknown): AsyncGenerator<unknown> {
        expect(endpoint).toBe('session/follow')
        expect(payload).toMatchObject({ args: { address: { kind: 'session', sessionId: 's1' } } })
        yield snapshot
        yield { type: 'event', event: { seq: 2, time: 3, type: 'tool/call', name: 'read', arguments: '{}' } }
        yield { type: 'assistant-stream', frame: { type: 'start', attemptId: 'a1', revision: 0 } }
        yield { type: 'assistant-stream', frame: { type: 'chunk', index: 0, chunk: {} } }
        yield { type: 'assistant-stream', frame: { type: 'end', index: 0, outcome: null } }
      },
    }
    const streams = createSessionStreams(mux as never, createWebConnectionRpc(fakeFetch([]).impl))
    const frames = []
    for await (const frame of streams.follow({ address: { kind: 'session', sessionId: 's1' }, assistantStream: true }, new AbortController().signal)) {
      frames.push(frame)
    }
    expect(frames[0].type).toBe('snapshot')
    expect(frames[1].type).toBe('event')
    expect(frames[2].type).toBe('assistant-stream')
    const parsed = frames[0] as { type: string, hasMore: boolean, cursor: number }
    expect(parsed.hasMore).toBe(true)
    expect(parsed.cursor).toBe(2)
  })

  it('rejects a malformed snapshot instead of rendering a fabricated page', async () => {
    const mux = {
      open: async function * (): AsyncGenerator<unknown> {
        yield { type: 'snapshot', cursor: 'not-a-number' }
      },
    }
    const streams = createSessionStreams(mux as never, createWebConnectionRpc(fakeFetch([]).impl))
    await expect(async () => {
      for await (const _frame of streams.follow({ address: { kind: 'session', sessionId: 's1' } }, new AbortController().signal)) {
        void _frame
      }
    }).rejects.toThrow(/invalid snapshot frame/)
  })

  it('keeps a terminal stream local (no carrier socket from the stream face)', async () => {
    let opened = false
    const mux = {
      open: async function * (): AsyncGenerator<unknown> {
        opened = true
        yield { type: 'baseline', value: { projections: {} } }
        yield { type: 'projection', sessionId: 's1', key: 'k', value: 1, seq: 1 }
      },
    }
    const streams = createSessionStreams(mux as never, createWebConnectionRpc(fakeFetch([]).impl))
    const frames = []
    for await (const frame of streams.control(new AbortController().signal)) {
      frames.push(frame)
    }
    expect(opened).toBe(true)
    expect(frames.length).toBe(2)
  })
})

describe('store and presentation', () => {
  it('projects the display title chain and dot classes', () => {
    expect(displayTitleOf('自定义标题', '/home/u/fly-rafter', 's1')).toBe('自定义标题')
    // The dsh source: a defined (possibly empty) title renders verbatim.
    expect(displayTitleOf('', '/home/u/fly-rafter', 's1')).toBe('')
    expect(displayTitleOf(undefined, '/home/u/fly-rafter', 's1')).toBe('fly-rafter')
    expect(displayTitleOf(undefined, undefined, 's3')).toBe('s3')
    expect(workspaceTitleOf('/a/b/proj')).toBe('proj')
    expect(workspaceTitleOf('/a/b/proj/')).toBe('proj')
    expect(dotClass('running')).toBe('dotRunning')
    expect(dotClass('completed')).toBe('dotCompleted')
    expect(dotClass('waiting')).toBe('dotWaiting')
    expect(dotClass('idle')).toBe('dotIdle')
    expect(WATERMARK_BASE).toBe(5)
    // An absent timestamp never fabricates recency.
    expect(relativeTime(0, 1000)).toBe('—')
  })

  it('appends events and settles waterfalls on the store', () => {
    const store = new AppStore()
    store.selectSession('s1')
    store.appendEvent('s1', { seq: 0, time: 1, type: 'user/message' })
    store.appendEvent('s1', { seq: 1, time: 2, type: 'assistant/message' })
    expect(store.timeline('s1').events.length).toBe(2)
    store.setTimelineTerminal('s1', 'session/not-found: gone')
    expect(store.timeline('s1').terminal).toEqual({ error: 'session/not-found: gone' })
    let replied: unknown
    store.putApproval({ eventId: 'e1', request: {}, settled: undefined, reply: (outcome) => { replied = outcome } })
    const card = store.getSnapshot().approvals[0]
    store.settleApproval('e1', 'allowed-once')
    card.reply?.({ kind: 'result', value: { answer: 'allowed-once' } })
    expect(store.getSnapshot().approvals[0].settled).toBe('allowed-once')
    expect(replied).toEqual({ kind: 'result', value: { answer: 'allowed-once' } })
    store.putQuestion({ eventId: 'q1', request: {}, settled: undefined, reply: undefined })
    store.settleQuestion('q1', 'answered')
    expect(store.getSnapshot().questions[0].settled).toBe('answered')
    expect(emptyTimeline().events.length).toBe(0)
  })
})

describe('component rendering (renderToStaticMarkup)', () => {
  it('renders backend-ordered rows with the sample classes and watermark', () => {
    const rows = [
      ...ROWS,
      ...Array.from({ length: 6 }, (_, index) => ({
        sessionId: `m${String(index)}`, updatedAt: 500 - index, agentAvailable: false, running: false, blank: false, cwd: '/w',
      })),
    ]
    const markup = renderToStaticMarkup(createElement(SessionList, listProps(rows) as never))
    // Count the row cells only: the action wrapper's `sessionRowWrap` class
    // must not be mistaken for a row.
    expect((markup.match(/class="sessionRow(?: |")/g) ?? []).length).toBe(WATERMARK_BASE)
    expect(markup).toContain('sessionRow selected')
    // WEB-02: the flat rows render bare without a header prop — the
    // fabricated workspace name is gone; the Ungrouped label rides
    // `flatHeading`.
    expect(markup).not.toContain('projectRow')
    expect(markup).not.toContain('fly-rafter')
    const headed = renderToStaticMarkup(
      createElement(SessionList, { ...listProps(rows), flatHeading: '未分组' } as never),
    )
    expect(headed).toContain('>未分组</span>')
    expect(headed).toContain('projectRow')
    expect(markup).toContain('dotRunning')
    expect(markup).toContain('展开其余 3 个会话')
  })

  it('WEB-15: the flat arm honours the archived filter, the ordering, and answers an emptied filter honestly', () => {
    const rows = [
      { sessionId: 'a', updatedAt: 100, agentAvailable: false, running: false, blank: false, cwd: '/w' },
      { sessionId: 'b', updatedAt: 300, agentAvailable: false, running: false, blank: false, cwd: '/w' },
      { sessionId: 'c', updatedAt: 200, agentAvailable: false, running: false, blank: false, cwd: '/w' },
    ]
    // `updated` sorts newest-first with the id tiebreak (the dsh
    // `orderByRecency`); `manual` keeps the backend order.
    const updated = renderToStaticMarkup(
      createElement(SessionList, { ...listProps(rows), orderBy: 'updated' } as never),
    )
    expect(updated.indexOf('data-id="b"')).toBeLessThan(updated.indexOf('data-id="c"'))
    expect(updated.indexOf('data-id="c"')).toBeLessThan(updated.indexOf('data-id="a"'))
    const manual = renderToStaticMarkup(createElement(SessionList, listProps(rows) as never))
    expect(manual.indexOf('data-id="a"')).toBeLessThan(manual.indexOf('data-id="b"'))
    // `default` hides the archived row; `only` restricts to it; `show`
    // mixes it back in place.
    const archivedIds = ['b']
    const hiding = renderToStaticMarkup(
      createElement(SessionList, { ...listProps(rows), archivedSessionIds: archivedIds } as never),
    )
    expect(hiding).not.toContain('data-id="b"')
    const only = renderToStaticMarkup(
      createElement(SessionList, {
        ...listProps(rows), archivedSessionIds: archivedIds, archivedFilter: 'only',
      } as never),
    )
    expect(only).toContain('data-id="b"')
    expect(only).not.toContain('data-id="a"')
    // An archived-only view with nothing archived answers honestly (WEB-15
    // 筛选说明) instead of rendering a blank region — the same copy the
    // tree arm uses for the identical filter state.
    const nothingArchived = renderToStaticMarkup(
      createElement(SessionList, { ...listProps(rows), archivedFilter: 'only' } as never),
    )
    expect(nothingArchived).toContain('无已归档会话')
    expect(nothingArchived).not.toContain('data-id="a"')
    expect(nothingArchived).not.toContain('无匹配会话')
    // The default filter hiding every archived row names the actual cause
    // instead of a search miss.
    const allArchived = renderToStaticMarkup(
      createElement(SessionList, { ...listProps(rows), archivedSessionIds: ['a', 'b', 'c'] } as never),
    )
    expect(allArchived).toContain('已归档会话已隐藏')
    expect(allArchived).not.toContain('无匹配会话')
    expect(allArchived).not.toContain('data-id="a"')
    const showing = renderToStaticMarkup(
      createElement(SessionList, {
        ...listProps(rows), archivedSessionIds: archivedIds, archivedFilter: 'show',
      } as never),
    )
    expect(showing).toContain('data-id="b"')
    expect(showing).toContain('data-id="a"')
  })

  it('renders the backend error verbatim in the status line', () => {
    const markup = renderToStaticMarkup(createElement(SessionList, listProps([], { error: 'gateway/internal: listing failed', selectedId: undefined }) as never))
    expect(markup).toContain('gateway/internal: listing failed')
  })

  it('renders user, assistant, tool and shimmer rows from the timeline', () => {
    const timeline = {
      events: [
        { seq: 0, time: 1, type: 'user/message', data: { content: [{ type: 'text', text: 'hi' }] } },
        { seq: 1, time: 2, type: 'assistant/message', data: { message: { content: [{ type: 'text', text: 'hello' }] } } },
        { seq: 2, time: 3, type: 'tool/call', data: { name: 'read', arguments: '{}' } },
        { seq: 3, time: 4, type: 'mystery/event', surfaceOp: 'append' },
      ],
      cursor: 0, hasMore: false,
      // A live attempt after a block-start keeps the running shimmer visible.
      assistant: [
        { type: 'start' as const, attemptId: 'a', revision: 1, turn: 1, step: 1 },
        { type: 'chunk' as const, attemptId: 'a', revision: 2, index: 0, chunk: { type: 'block-start', index: 0, blockType: 'text' } },
      ],
      terminal: undefined,
    }
    const markup = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    expect(markup).toContain('userBubble')
    expect(markup).toContain('hi')
    expect(markup).toContain('assistantBody')
    expect(markup).toContain('hello')
    expect(markup).toContain('toolRoot')
    expect(markup).toContain('read')
    // An unknown event type renders an explicit unknown-surface row, never a
    // silent skip and never a fabricated card.
    expect(markup).toContain('未知 surface 事件：mystery/event')
    expect(markup).toContain('shimmer')
  })

  it('renders the terminal error row instead of a quiet end', () => {
    const timeline = { events: [], cursor: 0, hasMore: false, assistant: [], terminal: { error: 'gateway/internal: boom' } }
    const markup = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    expect(markup).toContain('gateway/internal: boom')
  })

  it('renders the user-bubble copy affordance when a copy action is supplied (E1)', () => {
    const timeline = {
      events: [{ seq: 1, time: 2, type: 'user/message', data: { message: { id: 'u1', role: 'user', content: [{ type: 'text', text: 'copy me' }], source: { kind: 'user' } } } }],
      cursor: 0, hasMore: false, assistant: [], terminal: undefined,
    }
    const withAction = renderToStaticMarkup(createElement(ChatFlow, {
      sessionId: 's1', timeline, actions: { onCopy: () => {} },
    }))
    expect(withAction).toContain('userCopy')
    // Without the action seat the copy control is absent (no dead button).
    const withoutAction = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    expect(withoutAction).not.toContain('userCopy')
  })

  it('mounts the load-earlier seat only on a truncated timeline with a loader (WEB-04)', () => {
    const events = [{ seq: 1, time: 2, type: 'user/message', data: { message: { id: 'u1', role: 'user', content: [{ type: 'text', text: 'older' }], source: { kind: 'user' } } } }]
    const truncated = { events, cursor: 120, hasMore: true, assistant: [], terminal: undefined }
    const withSeat = renderToStaticMarkup(createElement(ChatFlow, {
      sessionId: 's1', timeline: truncated, onLoadEarlier: () => {},
    }))
    expect(withSeat).toContain('chatOlder')
    expect(withSeat).toContain('加载更早')
    // In flight: the pending caption replaces the label and disables the button.
    const pending = renderToStaticMarkup(createElement(ChatFlow, {
      sessionId: 's1', timeline: truncated, onLoadEarlier: () => {}, loadEarlierPending: true,
    }))
    expect(pending).toContain('加载中')
    expect(pending).toMatch(/button[^>]*disabled[^>]*>\s*加载中/)
    // A truncated timeline without the loader renders no seat (the dock chat).
    const seatless = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline: truncated }))
    expect(seatless).not.toContain('chatOlder')
    // A settled timeline renders no seat even with the loader present.
    const settled = { events, cursor: 1, hasMore: false, assistant: [], terminal: undefined }
    const complete = renderToStaticMarkup(createElement(ChatFlow, {
      sessionId: 's1', timeline: settled, onLoadEarlier: () => {},
    }))
    expect(complete).not.toContain('chatOlder')
  })

  it('renders the approval card with the exact decision words', () => {
    const markup = renderToStaticMarkup(createElement(ApprovalSeat, {
      cards: [{ eventId: 'e1', request: { toolName: 'bash' }, settled: undefined, reply: undefined }],
      onAnswer: async () => {},
      events: [],
    }))
    expect(markup).toContain('data-approval-key="e1"')
    expect(markup).toContain('允许一次')
    expect(markup).toContain('拒绝')
    expect(markup).toContain('bash')
  })

  it('renders the unavailable settled state (fail-closed presentation)', () => {
    const markup = renderToStaticMarkup(createElement(ApprovalSeat, {
      cards: [{ eventId: 'e1', request: {}, settled: 'unavailable', reply: undefined }],
      onAnswer: async () => {},
      events: [],
    }))
    expect(markup).toContain('data-approval-unavailable="e1"')
    expect(markup).toContain('应答链不可用')
  })

  it('disables send when disconnected or empty (the ladder drives the chrome)', () => {
    const markup = renderToStaticMarkup(createElement(Composer, {
      sessionId: 's1', connection: 'disconnected', busyError: undefined, prompting: false,
      running: false, onPrompt: async () => true, onCancel: () => {},
    }))
    expect(markup).toContain('disabled')
    const busy = renderToStaticMarkup(createElement(Composer, {
      sessionId: 's1', connection: 'connected', busyError: 'session/agent-busy: prompt rejected',
      prompting: false, running: true, onPrompt: async () => true, onCancel: () => {},
    }))
    expect(busy).toContain('session/agent-busy')
    expect(busy).toContain('取消')
  })

  it('WEB-10: the no-session card is the workspace-picker trigger and names the prerequisite', () => {
    const markup = renderToStaticMarkup(createElement(Composer, {
      sessionId: undefined, connection: 'connected', busyError: undefined, prompting: false,
      running: false, onPrompt: async () => true, onCancel: () => {},
      workspaceTrigger: { onRequestWorkspace: () => {} },
      workspacePickerOpen: false,
    }))
    // The whole capsule acts as the pick target (the dsh cardWorkspaceTrigger).
    expect(markup).toContain('inputCardWorkspaceTrigger')
    // The placeholder names the prerequisite instead of the generic invite.
    expect(markup).toContain('选择一个工作区开始')
    // The editor acts as the trigger (the dsh DraftEditor trigger face).
    expect(markup).toContain('aria-label="选择工作区"')
    expect(markup).toContain('aria-haspopup="menu"')
    expect(markup).toContain('tabindex="0"')
    // No session, no chips (the dsh InputBar mounts the seats per session).
    expect(markup).not.toContain('cbChip')
  })

  it('WEB-12: a blank session keeps the model seat parked on the 请选择模型 fallback', () => {
    const markup = renderToStaticMarkup(createElement(Composer, {
      sessionId: 's-blank', connection: 'connected', busyError: undefined, prompting: false,
      running: false, onPrompt: async () => true, onCancel: () => {},
      base: {
        permissionLabel: '工作区内修改',
        permissionSelectedValue: 'workspace-write',
        permissionOptions: [
          { value: 'read-only', name: 'read-only' },
          { value: 'workspace-write', name: 'workspace-write' },
          { value: 'danger-full-access', name: 'danger-full-access' },
        ],
        modelLabel: undefined,
        modelOptions: [{ provider: 'deepseek', model: 'v4', name: 'DeepSeek-V4' }],
        modelSelectedId: undefined,
        onPickPermission: () => {},
        onPickModel: () => {},
      },
    }))
    // The unset selection renders the seat with the fallback label instead
    // of hiding it (the dsh trigger.fallback face).
    expect(markup).toContain('请选择模型')
    expect(markup).toContain('aria-label="请选择模型"')
    expect(markup).toContain('cbChipModel')
  })

  it('WEB-11: the permission chip hides while its value source is unavailable (the dsh null arm)', () => {
    // permissionLabel answers '' when neither the projection nor the
    // catalogue can name a value — rendering the chip would be an unlabeled
    // dead pill (the dsh PermissionSelect returns null in the same state).
    const markup = renderToStaticMarkup(createElement(Composer, {
      sessionId: 's1', connection: 'connected', busyError: undefined, prompting: false,
      running: false, onPrompt: async () => true, onCancel: () => {},
      base: {
        permissionLabel: '',
        permissionSelectedValue: undefined,
        permissionOptions: [],
        modelLabel: undefined,
        modelOptions: [{ provider: 'deepseek', model: 'v4', name: 'DeepSeek-V4' }],
        modelSelectedId: undefined,
        onPickPermission: () => {},
        onPickModel: () => {},
      },
    }))
    expect(markup).not.toContain('访问模式')
    expect(markup).toContain('cbChipModel')
  })

  it('WEB-11: the permission chip announces the current mode and the projected value rides the label', () => {
    const markup = renderToStaticMarkup(createElement(Composer, {
      sessionId: 's1', connection: 'connected', busyError: undefined, prompting: false,
      running: false, onPrompt: async () => true, onCancel: () => {},
      base: {
        permissionLabel: '工作区内修改',
        permissionSelectedValue: 'workspace-write',
        permissionOptions: [{ value: 'workspace-write', name: 'workspace-write' }],
        modelLabel: 'DeepSeek-V4 · High',
        modelOptions: [{ provider: 'deepseek', model: 'v4', name: 'DeepSeek-V4' }],
        modelSelectedId: 'deepseek/v4',
        onPickPermission: () => {},
        onPickModel: () => {},
      },
    }))
    expect(markup).toContain('aria-label="访问模式，当前：工作区内修改"')
    expect(markup).not.toContain('Standard mode')
    expect(markup).toContain('DeepSeek-V4 · High')
    expect(markup).toContain('aria-label="选择模型，当前 DeepSeek-V4"')
  })

  it('renders the real wire event envelope (payload under data)', () => {
    const timeline = {
      events: [
        { seq: 0, time: 1700000000000, type: 'user/message', data: { content: [{ type: 'text', text: 'wire 形状' }] } },
        { seq: 1, time: 1700000001000, type: 'assistant/message', data: { message: { content: [{ type: 'text', text: '助手文本' }] } } },
        { seq: 2, time: 1700000002000, type: 'tool/call', data: { name: 'bash', arguments: '{}' } },
      ],
      cursor: 0, hasMore: false,
      assistant: [],
      terminal: undefined,
    }
    const markup = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    expect(markup).toContain('wire 形状')
    expect(markup).toContain('助手文本')
    expect(markup).toContain('bash')
    expect(markup).toContain('userMeta')
  })

  // PRD 18.5 item 3 lists reasoning on the timeline; the dsh ReasoningRow folds
  // one message's reasoning blocks into a single disclosure. A message carrying
  // both a reasoning block and a text block must render BOTH: the summary is the
  // reasoning's first line, and the text block is still the answer body.
  it('renders a reasoning row beside the answer text', () => {
    const timeline = {
      events: [
        {
          seq: 0,
          time: 1700000000000,
          type: 'assistant/message',
          data: {
            message: {
              content: [
                { type: 'reasoning', text: '先确认形状。\n再动手实现。' },
                { type: 'text', text: '答案正文' },
              ],
            },
          },
        },
      ],
      cursor: 0, hasMore: false,
      assistant: [],
      terminal: undefined,
    }
    const markup = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    // The reasoning disclosure's roots and copy.
    expect(markup).toContain('reasoningRoot')
    expect(markup).toContain('reasoningTitle')
    expect(markup).toContain('reasoningSummary')
    expect(markup).toContain('thinkBody')
    expect(markup).toContain('思考')
    // The collapsed summary is the first non-empty line only.
    expect(markup).toContain('先确认形状。')
    // A non-empty first line turns the preview on and gives the separator its
    // dsh class so the dot renders between title and summary (D54). Without
    // data-preview and the reasoningSeparator class a "思考 ·" dot dangles on
    // an empty summary.
    expect(markup).toContain('data-preview')
    expect(markup).toContain('reasoningSeparator')
    // The answer body is still the text block, not the reasoning.
    expect(markup).toContain('答案正文')
    // The reasoning is rendered exactly once — by the ReasoningRow disclosure,
    // never a second time inside the AssistantMarkdown body.
    expect((markup.match(/reasoningRoot/g) ?? []).length).toBe(1)
  })

  // A message whose only block is reasoning (a pure-thinking assistant turn) must
  // still show the reasoning row — the earlier contentText dropped it entirely and
  // left an empty assistant body.
  it('renders a reasoning-only message without an empty answer line', () => {
    const timeline = {
      events: [
        {
          seq: 0,
          time: 1700000000000,
          type: 'assistant/message',
          data: { message: { content: [{ type: 'reasoning', text: '只有思考' }] } },
        },
      ],
      cursor: 0, hasMore: false,
      assistant: [],
      terminal: undefined,
    }
    const markup = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    expect(markup).toContain('reasoningRoot')
    expect(markup).toContain('只有思考')
  })

  // A message with no reasoning block renders no reasoning row (no fabricated
  // empty disclosure).
  it('renders no reasoning row when the message carries none', () => {
    const timeline = {
      events: [
        {
          seq: 0,
          time: 1700000000000,
          type: 'assistant/message',
          data: { message: { content: [{ type: 'text', text: '普通回答' }] } },
        },
      ],
      cursor: 0, hasMore: false,
      assistant: [],
      terminal: undefined,
    }
    const markup = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    expect(markup).not.toContain('reasoningRoot')
    expect(markup).toContain('普通回答')
  })

  // A reasoning block whose first line is empty (synthetic `思考` labels, blank
  // leading whitespace) must render the title alone: the collapsed summary and
  // its separator stay hidden (the dsh data-preview gate), never a "思考 ·" dot
  // dangling into the turn body (D54).
  it('hides the reasoning separator when the first line is empty', () => {
    const timeline = {
      events: [
        {
          seq: 0,
          time: 1700000000000,
          type: 'assistant/message',
          data: {
            message: {
              content: [
                { type: 'reasoning', text: '\n\n' },
                { type: 'text', text: '答案' },
              ],
            },
          },
        },
      ],
      cursor: 0, hasMore: false,
      assistant: [],
      terminal: undefined,
    }
    const markup = renderToStaticMarkup(createElement(ChatFlow, { sessionId: 's1', timeline }))
    // A whitespace-only reasoning block is dropped at the body (AssistantMarkdown
    // omits blank reasoning) and at the row (AssistantStepRow guards the trimmed
    // text), so no disclosure — and no dangling "思考 ·" dot — paints (D54).
    expect(markup).not.toContain('reasoningRoot')
    expect(markup).toContain('答案')
    expect(markup).not.toContain('data-preview')
  })
})

describe('forwarded-event registry', () => {
  it('covers the 32 dsh names exactly once', () => {
    expect(registryCoversDshWhitelist()).toBe(true)
    expect(FORWARDED_EVENT_TABLE.length).toBe(32)
  })

  it('routes the five list rows, two waterfalls, and ignores dead names', () => {
    expect(routeOf('api-session/added')).toBe(EventRoute.SessionList)
    expect(routeOf('api-session/status')).toBe(EventRoute.SessionList)
    expect(routeOf('approval/request')).toBe(EventRoute.Approval)
    expect(routeOf('user-questions/request')).toBe(EventRoute.Question)
    expect(routeOf('commands/change')).toBe(EventRoute.Timeline)
    expect(routeOf('deepseek-account/session-expired')).toBe(EventRoute.Dead)
    expect(routeOf('cordis/request-run')).toBe(EventRoute.Dead)
    expect(routeOf('plugin-market/changed')).toBe(EventRoute.Dead)
    expect(routeOf('settings/document-updated')).toBe(EventRoute.Timeline)
    // W4-b: the schedule change edge went live (fr-schedule emits it
    // after every durable task write).
    expect(routeOf('schedule/changed')).toBe(EventRoute.Timeline)
    // W3-b: the preset selection edge went live and the adapters-updated
    // notification went new-emit; both ride the timeline route.
    expect(routeOf('agent-preset/selected')).toBe(EventRoute.Timeline)
    expect(routeOf('llm/adapters-updated')).toBe(EventRoute.Timeline)
    expect(routeOf('llm/models-updated')).toBe(EventRoute.Timeline)
    expect(routeOf('web/providers-changed')).toBe(EventRoute.Timeline)
    expect(routeOf('plugin-manager/update-state')).toBe(EventRoute.Dead)
  })

  it('subscribes only live rows and never the dead or waterfall names', () => {
    const subscribed: string[] = []
    const registry = new ForwardedEventRegistry(
      (event) => { subscribed.push(event); return () => {} },
      () => {}, () => {}, () => {},
    )
    expect(subscribed).toContain('api-session/added')
    expect(subscribed).toContain('api-session/activity')
    expect(subscribed).toContain('api-session/error')
    expect(subscribed).toContain('api-session/removed')
    expect(subscribed).toContain('api-session/status')
    expect(subscribed).toContain('commands/change')
    expect(subscribed).toContain('credentials/record-updated')
    expect(subscribed).toContain('credentials/reference-updated')
    expect(subscribed).toContain('goal/activation-changed')
    // W3-b: the two flipped entries subscribe. W4-b: the schedule
    // change edge subscribes too.
    expect(subscribed).toContain('agent-preset/selected')
    expect(subscribed).toContain('llm/adapters-updated')
    expect(subscribed).toContain('llm/models-updated')
    expect(subscribed).toContain('web/providers-changed')
    expect(subscribed).toContain('schedule/changed')
    expect(subscribed).not.toContain('approval/request')
    expect(subscribed).not.toContain('user-questions/request')
    expect(subscribed).not.toContain('deepseek-account/session-expired')
    expect(subscribed).not.toContain('plugin-market/changed')
    expect(subscribed.length).toBe(16)
    registry.dispose()
  })
})
