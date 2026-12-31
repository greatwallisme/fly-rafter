/** The `mcpManager` api surface: watch frame validation, the mux stream
 * adapter and the restart/probe commands. */

import { describe, expect, it } from 'vitest'
import {
  createMcpManagerApi,
  mcpManagerProbe,
  mcpManagerRestart,
  parseMcpServerList,
} from '../../src/api/mcp.ts'
import { ApiError } from '../../src/api/rpc.ts'

const view = {
  name: 'github',
  configured: true,
  status: { state: 'disabled' },
}

describe('parseMcpServerList', () => {
  it('accepts a complete server list and rejects malformed frames', () => {
    expect(parseMcpServerList([view])).toEqual([view])
    expect(() => parseMcpServerList({ servers: [] })).toThrow()
    expect(() => parseMcpServerList([{ name: 'github', configured: true, status: null }])).toThrow()
    expect(() => parseMcpServerList([{ name: 'github', configured: 'yes', status: { state: 'disabled' } }])).toThrow()
  })
})

describe('mcpManager commands', () => {
  function scripted(handlers: Record<string, (args: unknown) => unknown>) {
    const payloads: Record<string, unknown> = {}
    return {
      payloads,
      async call(_channel: string, endpoint: string, payload: unknown) {
        const args = (payload as { args?: unknown }).args
        payloads[endpoint] = args
        const handler = handlers[endpoint]
        if (handler === undefined) throw new ApiError('gateway/invocation-unavailable', `no handler for ${endpoint}`, {})
        return { ok: true as const, value: handler(args) }
      },
    }
  }

  it('forwards restart and probe with the server name', async () => {
    const rpc = scripted({
      'mcpManager/restart': () => ({}),
      'mcpManager/probe': () => ({ ok: true, toolNames: ['echo'], truncated: false, closeConfirmed: true }),
    })
    await mcpManagerRestart(rpc as never, 'github')
    const probed = await mcpManagerProbe(rpc as never, 'github')
    expect(probed.closeConfirmed).toBe(true)
    expect(rpc.payloads['mcpManager/restart']).toEqual({ name: 'github' })
    expect(rpc.payloads['mcpManager/probe']).toEqual({ name: 'github' })
  })

  it('surfaces a probe close failure as a result, not an exception', async () => {
    const rpc = scripted({
      'mcpManager/probe': () => ({
        ok: false,
        stage: 'connect',
        message: 'boom',
        closeConfirmed: false,
        cleanupError: 'MCP cleanup did not settle',
      }),
    })
    const result = await mcpManagerProbe(rpc as never, 'github')
    expect(result.ok).toBe(false)
    expect(result.cleanupError).toBe('MCP cleanup did not settle')
  })

  it('streams parsed server lists over the mux watch endpoint', async () => {
    const opened: string[] = []
    const mux = {
      async *open(endpoint: string, payload: unknown) {
        opened.push(`${endpoint}:${JSON.stringify(payload)}`)
        yield [view]
        yield [{ ...view, status: { state: 'connected', toolCount: 2, connectedAt: 1 } }]
      },
    }
    const api = createMcpManagerApi(scripted({}) as never, mux as never)
    const frames: unknown[] = []
    for await (const frame of api.watch(new AbortController().signal)) frames.push(frame)
    expect(opened).toEqual(['mcpManager/watch:{"args":{}}'])
    expect(frames).toHaveLength(2)
    expect((frames[1] as typeof view[])[0]?.status).toEqual({ state: 'connected', toolCount: 2, connectedAt: 1 })
  })
})
