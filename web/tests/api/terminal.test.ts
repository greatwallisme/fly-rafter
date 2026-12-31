/** The terminal hand-back api and the Agent control metadata surface. */

import { describe, expect, it } from 'vitest'
import { terminalHandBack, type WebTerminalInfo } from '../../src/api/terminal.ts'

describe('terminalHandBack', () => {
  function scripted(outcome: string) {
    const payloads: Record<string, unknown> = {}
    const rpc = {
      async call(_channel: string, endpoint: string, payload: unknown) {
        payloads[endpoint] = (payload as { args?: unknown }).args
        return { ok: true as const, value: { outcome } }
      },
    }
    return { rpc, payloads }
  }

  it('forwards the confirmation flag and returns the outcome', async () => {
    const { rpc, payloads } = scripted('needs-confirmation')
    const outcome = await terminalHandBack(rpc as never, 's1', 't1', false)
    expect(outcome).toBe('needs-confirmation')
    expect(payloads['terminal/handBack']).toEqual({ agentId: 's1', id: 't1', confirmed: false })
  })

  it('carries the Agent control metadata fields', () => {
    const info: WebTerminalInfo = {
      id: 't1',
      title: 'main',
      shell: { path: '/bin/bash', args: ['-i'], name: 'bash' },
      cwd: '/w',
      cols: 80,
      rows: 24,
      state: 'running',
      exitCode: null,
      origin: 'agent',
      control: 'user',
      agentReleased: true,
      sandboxMode: 'workspace-write',
    }
    expect(info.control).toBe('user')
    expect(info.origin).toBe('agent')
  })
})
