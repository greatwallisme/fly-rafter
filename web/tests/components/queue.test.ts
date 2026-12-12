import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { QueueDock } from '../../src/components/queue/QueueDock.tsx'
import { updateSessionQueue, steerAll } from '../../src/api/queue.ts'
import { ApiError } from '../../src/api/rpc.ts'

const noopImage = async () => 'data:image/png;base64,AA=='

function dock(rows: readonly { id: string, text: string }[], running = true) {
  return createElement(QueueDock, {
    inbox: { 'next-turn': rows.map(({ id, text }) => ({ id, content: [{ type: 'text' as const, text }] })) },
    running,
    pending: [],
    queueMutable: true,
    updateQueue: async () => {},
    notify: () => {},
    loadImage: noopImage,
  })
}

describe('QueueDock (H5, the dsh QueueDock port)', () => {
  it('renders one durable row with edit, remove, and running Steer actions', () => {
    const html = renderToStaticMarkup(dock([{ id: 'm1', text: 'first\nsecond' }]))
    expect(html).toContain('data-queue-dock')
    expect(html).toContain('first second')
    expect(html).toContain('编辑排队消息')
    expect(html).toContain('删除排队消息')
    expect(html).not.toContain('disabled="" aria-label="插话发送"')
    expect(html).not.toContain('textarea')
  })

  it('collapses multiple rows behind a count and disables Steer while idle', () => {
    const html = renderToStaticMarkup(dock([
      { id: 'm1', text: 'one' }, { id: 'm2', text: 'two' },
    ], false))
    expect(html).toContain('2 条排队消息')
    expect(html).toContain('aria-expanded="false"')
    expect(html).toContain('<ul id="')
    expect(html).toContain('hidden=""')
    expect(html).not.toContain('>one<')
    const idle = renderToStaticMarkup(dock([{ id: 'm1', text: 'one' }], false))
    expect(idle).toMatch(/aria-label="插话发送"[^>]*disabled=""/u)
  })

  it('an empty queue and read-only rows do not fabricate controls', () => {
    expect(renderToStaticMarkup(dock([]))).toBe('')
    const html = renderToStaticMarkup(createElement(QueueDock, {
      inbox: { 'next-turn': [{ id: 'm1', content: [{ type: 'text' as const, text: 'child' }] }] },
      running: true,
      pending: [],
      queueMutable: false,
      updateQueue: async () => {},
      notify: () => {},
      loadImage: noopImage,
    }))
    expect(html).toContain('child')
    expect(html).not.toContain('button')
  })

  it('degrades a malformed wire row without aborting the application render', () => {
    expect(renderToStaticMarkup(createElement(QueueDock, {
      inbox: { 'next-turn': [null] },
      running: true,
      pending: [],
      queueMutable: true,
      updateQueue: async () => {},
      notify: () => {},
      loadImage: noopImage,
    }))).toBe('')
  })

  it('renders a pending queued submission as sending before the projection admits it', () => {
    const html = renderToStaticMarkup(createElement(QueueDock, {
      inbox: undefined,
      running: true,
      pending: [{ sessionId: 's1', requestId: 'r1', placement: 'queued', text: 'sending text', attachments: [], drafts: [] }],
      queueMutable: true,
      updateQueue: async () => {},
      notify: () => {},
      loadImage:noopImage,
    }))
    expect(html).toContain('data-submission-echo')
    expect(html).toContain('sending text')
    expect(html).toContain('发送中…')
    expect(html).toMatch(/编辑排队消息[^>]*disabled/)
  })
})

describe('session.updateQueue convergence', () => {
  it('converges a Steer claim/turn-close race but refuses edit/remove failures', async () => {
    const codes = ['session/steer-unavailable', 'session/queue-item-not-found']
    for (const failure of codes) {
      const rpc = async () => { throw new ApiError(failure, 'closed', {}) }
      await expect(updateSessionQueue(rpc, 's1', 'm1', { kind: 'steer' })).resolves.toBe(false)
      await expect(updateSessionQueue(rpc, 's1', 'm1', { kind: 'remove' })).rejects.toMatchObject({ code: failure })
    }
  })
  it('only launches one FIFO steer loop and stops after the closing window', async () => {
    let active = 0
    const calls: string[] = []
    const rpc = async (...args: readonly unknown[]) => {
      const payload = args[1] as { args: { itemId: string } }
      active += 1
      calls.push(payload.args.itemId)
      if (calls.length === 1) throw new ApiError('session/steer-unavailable', 'closed', {})
      return { payload }
    }
    const first = steerAll(rpc, 's1', ['m1', 'm2'])
    const second = steerAll(rpc, 's1', ['m1', 'm2'])
    expect(first).toBe(second)
    await second
    expect(calls).toEqual(['m1'])
    expect(active).toBe(1)
  })
})
