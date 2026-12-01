/**
 * Tool cards (LEDGER G): the `tool/call` + `tool/result` pair assembles into a
 * `ToolCallBlock`, PTC dispatch children fold underneath their parent, and the
 * dispatched keyed row renders the right structure. These bite the "one flat
 * generic tool line" defect (fr before this slice) and the "result never joins
 * its call" class the Rust contract probes cannot see.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { deriveTimeline } from '../../src/components/timeline.ts'
import { ChatFlow } from '../../src/components/ChatFlow.tsx'
import { toolRowFor, hasToolRow } from '../../src/components/tool/registry.ts'
import type { ToolResultNode } from '../../src/components/ui-primitives/dsh-deps.ts'
import type { AssistantStreamFrame, SessionEventLike } from '../../src/api/stream.ts'

function ev(seq: number, type: string, data: Record<string, unknown> = {}, time = seq * 1000): SessionEventLike {
  return { seq, time, type, data }
}

function render(events: readonly SessionEventLike[], extra: Record<string, unknown> = {}): string {
  return renderToStaticMarkup(createElement(ChatFlow, {
    sessionId: 's1',
    timeline: { events, cursor: 0, hasMore: false, assistant: [] as AssistantStreamFrame[], terminal: undefined },
    ...extra,
  }))
}

/** A settled bash tool call+result pair. The result carries its call id only at
 * `message.toolCallId`, matching the real dsh `tool/result` shape (no top-level
 * `callId`), so the join must use the message field. */
function bashPair(seq = 1, output = 'hello\n', isError = false): SessionEventLike[] {
  return [
    ev(seq, 'tool/call', { callId: 'c1', name: 'bash', step: 1, turn: 1, arguments: JSON.stringify({ command: 'echo hello', description: 'Say hello' }) }),
    ev(seq + 1, 'tool/result', {
      message: { role: 'tool', isError, toolCallId: 'c1', content: [{ type: 'text', text: output }], source: { kind: 'tool', callId: 'c1' } },
    }),
  ]
}

describe('tool node assembly', () => {
  it('a tool/call becomes a tool row carrying a running block', () => {
    const rows = deriveTimeline([ev(1, 'tool/call', { callId: 'c1', name: 'bash', arguments: '{}' })], [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    expect(tool).toBeDefined()
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    expect(tool.node.name).toBe('bash')
    expect('phase' in tool.node.block ? tool.node.block.phase : 'result').toBe('start')
  })

  it('a tool/result joins its call into a settled tool-result block', () => {
    const rows = deriveTimeline(bashPair(), [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    const block = tool.node.block as ToolResultNode
    expect(block.kind).toBe('tool-result')
    expect(block.isError).toBe(false)
    expect(block.content).toEqual([{ type: 'text', text: 'hello\n' }])
    expect(block.call).toEqual({ name: 'bash', argsRaw: JSON.stringify({ command: 'echo hello', description: 'Say hello' }) })
  })

  it('a failed result sets isError and keeps the error payload', () => {
    const rows = deriveTimeline(bashPair(1, 'boom', true), [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    expect((tool.node.block as ToolResultNode).isError).toBe(true)
  })

  it('PTC dispatch children fold underneath their settled parent', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'root', name: 'run_code', arguments: '{}' }),
      ev(2, 'tool/ptc-dispatch-start', { rootCallId: 'root', parentCallId: 'root', subCallId: 'sub1', name: 'read', arguments: '{"path":"a.ts"}' }),
      ev(3, 'tool/ptc-dispatch', { rootCallId: 'root', parentCallId: 'root', subCallId: 'sub1', name: 'read', content: [{ type: 'text', text: 'export {}' }], isError: false }),
      ev(4, 'tool/result', { callId: 'root', message: { isError: false, content: [{ type: 'text', text: 'ok' }] } }),
    ]
    const rows = deriveTimeline(events, [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    const block = tool.node.block as ToolResultNode
    expect(block.subCalls).toHaveLength(1)
    expect(block.subCalls[0]?.callId).toBe('sub1')
    const child = block.subCalls[0]
    expect(child !== undefined && 'kind' in child ? child.kind : 'running').toBe('tool-result')
  })

  it('a root tool error reads its structured error from data.error, not message.error', () => {
    // The real wire shape: error is a sibling of message, not inside it.
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'c1', name: 'bash', step: 1, turn: 1, arguments: '{}' }),
      ev(2, 'tool/result', {
        message: { isError: true, toolCallId: 'c1', content: [], source: { kind: 'tool', callId: 'c1' } },
        error: { name: 'AutoReviewDeniedError', code: 'AUTO_REVIEW_DENIED', reason: 'no' },
      }),
    ]
    const rows = deriveTimeline(events, [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    const block = tool.node.block as ToolResultNode
    expect(block.isError).toBe(true)
    expect(block.error).toEqual({ name: 'AutoReviewDeniedError', code: 'AUTO_REVIEW_DENIED', reason: 'no' })
  })

  it('PTC dispatch arguments (a JSON object) reach the child card, not an emptied string', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'root', name: 'run_code', arguments: '{}' }),
      ev(2, 'tool/ptc-dispatch-start', { rootCallId: 'root', parentCallId: 'root', subCallId: 'sub1', name: 'read', arguments: { path: 'a.ts' } }),
    ]
    const rows = deriveTimeline(events, [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    const child = (tool.node.block as ToolResultNode).subCalls[0]
    expect(child).toBeDefined()
    if (child === undefined || 'kind' in child || child.phase !== 'start') throw new Error('expected running child')
    expect(child.argsRaw).toBe(JSON.stringify({ path: 'a.ts' }))
    expect(child.args.text('path')).toBe('a.ts')
  })

  it('a settled subcall keeps its parentCallId (stays nested, not a root view)', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'root', name: 'run_code', arguments: '{}' }),
      ev(2, 'tool/ptc-dispatch-start', { rootCallId: 'root', parentCallId: 'root', subCallId: 'sub1', name: 'read', arguments: { path: 'a.ts' } }),
      ev(3, 'tool/ptc-dispatch', { rootCallId: 'root', parentCallId: 'root', subCallId: 'sub1', name: 'read', content: [{ type: 'text', text: 'ok' }], isError: false }),
    ]
    const rows = deriveTimeline(events, [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    const child = (tool.node.block as ToolResultNode).subCalls[0]
    if (child === undefined || !('kind' in child)) throw new Error('expected settled child')
    expect(child.parentCallId).toBe('root')
  })

  it('a tool/result whose tool/call is outside the window still renders a settled card', () => {
    // No tool/call precedes the result (a paged window starting mid-turn).
    const events: SessionEventLike[] = [
      ev(5, 'tool/result', { message: { isError: false, toolCallId: 'lost', content: [{ type: 'text', text: 'orphan output' }] } }),
    ]
    const rows = deriveTimeline(events, [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    expect(tool).toBeDefined()
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    const block = tool.node.block as ToolResultNode
    expect(block.callId).toBe('lost')
    expect(block.content).toEqual([{ type: 'text', text: 'orphan output' }])
  })

  it('a nested PTC dispatch (parent is itself a subcall) attaches at depth > 1', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'root', name: 'run_code', arguments: '{}' }),
      ev(2, 'tool/ptc-dispatch-start', { parentCallId: 'root', subCallId: 'sub1', name: 'run_code', arguments: {} }),
      ev(3, 'tool/ptc-dispatch-start', { parentCallId: 'sub1', subCallId: 'sub2', name: 'read', arguments: { path: 'b.ts' } }),
      ev(4, 'tool/ptc-dispatch', { parentCallId: 'sub1', subCallId: 'sub2', name: 'read', content: [{ type: 'text', text: 'deep' }], isError: false }),
    ]
    const rows = deriveTimeline(events, [])
    const tool = rows.find((row) => row.node.kind === 'tool')
    if (tool?.node.kind !== 'tool') throw new Error('expected tool node')
    const sub1 = (tool.node.block as ToolResultNode).subCalls[0]
    if (sub1 === undefined || 'kind' in sub1) throw new Error('expected running sub1')
    expect(sub1.subCalls).toHaveLength(1)
    expect(sub1.subCalls[0]?.callId).toBe('sub2')
  })
})

describe('tool row dispatch', () => {
  it('routes known tool names to a dedicated row and unknown ones to the generic card', () => {
    expect(hasToolRow('bash')).toBe(true)
    expect(hasToolRow('read')).toBe(true)
    expect(hasToolRow('edit')).toBe(true)
    expect(hasToolRow('todo_write')).toBe(true)
    expect(hasToolRow('some_unknown_tool')).toBe(false)
    // The generic card is the fallback for an unregistered name.
    expect(toolRowFor('some_unknown_tool')).toBe(toolRowFor('another_unknown_tool'))
  })

  it('routes web tools to the web card and read_image to the image card (dsh key table)', () => {
    // dsh registers web_search/web_fetch on WebRow and read_image on ReadImageRow;
    // misrouting them to the read/search rows would drop the web/answer card.
    expect(toolRowFor('web_search')).toBe(toolRowFor('web_fetch'))
    expect(toolRowFor('web_search')).not.toBe(toolRowFor('grep'))
    expect(toolRowFor('read_image')).not.toBe(toolRowFor('read'))
  })
})

describe('tool card rendering', () => {
  it('renders a bash card with its localized title and description', () => {
    const html = render(bashPair())
    // zh title for bash is 运行命令; the summary shows the call's description.
    expect(html).toContain('运行命令')
    expect(html).toContain('Say hello')
  })

  it('renders an edit card with the edited path summary', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'e1', name: 'edit', step: 1, turn: 1, arguments: JSON.stringify({ file_path: '/workspace/src/a.ts', old_string: 'a', new_string: 'b' }) }),
    ]
    const html = render(events, { cwd: '/workspace' })
    // zh title for edit is 编辑; the summary is the cwd-relative path.
    expect(html).toContain('编辑')
    expect(html).toContain('src/a.ts')
  })

  it('renders an unknown tool through the generic card title', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'u1', name: 'mystery_tool', step: 1, turn: 1, arguments: '{"x":1}' }),
    ]
    const html = render(events)
    // The generic card names the wire tool when it has no dedicated title.
    expect(html).toContain('mystery_tool')
  })

  it('renders the deliverables present card with its delivered paths', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'p1', name: 'present', step: 1, turn: 1, arguments: JSON.stringify({ files: [{ path: 'dist/app.js' }, { path: 'README.md' }] }) }),
      ev(2, 'tool/result', { callId: 'p1', message: { isError: false, content: [{ type: 'text', text: 'Delivered 2 files' }] } }),
    ]
    const html = render(events)
    // zh title for present is 交付文件; the collapsed summary lists the paths.
    expect(html).toContain('交付文件')
    expect(html).toContain('dist/app.js')
    expect(html).toContain('README.md')
  })

  it('renders the skill card with the skill name and instructions', () => {
    const events: SessionEventLike[] = [
      ev(1, 'tool/call', { callId: 'k1', name: 'skill', step: 1, turn: 1, arguments: JSON.stringify({ name: 'pdf-export' }) }),
      ev(2, 'tool/result', { callId: 'k1', message: { isError: false, content: [{ type: 'text', text: 'Use the pdf exporter helper.' }] } }),
    ]
    const html = render(events)
    // zh title for skill is 加载技能; the summary is the skill name.
    expect(html).toContain('加载技能')
    expect(html).toContain('pdf-export')
  })
})
