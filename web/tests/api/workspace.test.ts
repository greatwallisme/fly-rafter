/** The `workspaceFiles.search` client call: the dsh 0.4 sixth RPC payload
 * shape and its result/error pass-through. */

import { describe, expect, it } from 'vitest'
import { workspaceFileSearch } from '../../src/api/workspace.ts'

function scripted(result: { ok: boolean, value?: unknown, error?: { code: string, message: string } }) {
  const payloads: Record<string, unknown> = {}
  const signals: Record<string, AbortSignal | undefined> = {}
  return {
    payloads,
    signals,
    async call(_channel: string, endpoint: string, payload: unknown, signal?: AbortSignal) {
      payloads[endpoint] = (payload as { args?: unknown }).args
      signals[endpoint] = signal
      return result
    },
  }
}

describe('workspaceFileSearch', () => {
  it('sends the scope, WorkspaceLocation and request and returns the result', async () => {
    const reply = {
      matches: [{ path: 'src/app', type: 'directory' }, { path: 'src/app/main.ts', type: 'file' }],
      truncated: false,
      incomplete: true,
    }
    const rpc = scripted({ ok: true, value: reply })
    const request = {
      query: 'src/app',
      excludedPaths: ['node_modules'],
      includeHidden: false,
      respectGitignore: true,
    }
    const result = await workspaceFileSearch(
      rpc as never,
      's-1',
      { path: '/workspace', hostId: 'local-host' },
      request,
    )
    expect(result).toEqual(reply)
    expect(rpc.payloads['workspaceFiles/search']).toEqual({
      workspaceFileScopeId: 's-1',
      location: { path: '/workspace', hostId: 'local-host' },
      request,
    })
  })

  it('forwards the call AbortSignal to the RPC transport', async () => {
    const rpc = scripted({ ok: true, value: { matches: [], truncated: false, incomplete: false } })
    const controller = new AbortController()
    await workspaceFileSearch(rpc as never, 's-1', { path: '/workspace' }, {
      query: 'x',
      excludedPaths: [],
      includeHidden: false,
      respectGitignore: false,
    }, controller.signal)
    expect(rpc.signals['workspaceFiles/search']).toBe(controller.signal)
  })

  it('surfaces the gateway error code and message verbatim', async () => {
    const rpc = scripted({
      ok: false,
      error: { code: 'workspace-file/outside-workspace', message: '"/etc" is outside the workspace' },
    })
    await expect(workspaceFileSearch(rpc as never, 's-1', { path: '/etc' }, {
      query: 'x',
      excludedPaths: [],
      includeHidden: false,
      respectGitignore: false,
    })).rejects.toMatchObject({
      name: 'ApiError',
      code: 'workspace-file/outside-workspace',
      message: '"/etc" is outside the workspace',
    })
  })
})
