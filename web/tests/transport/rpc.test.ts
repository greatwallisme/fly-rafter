import { describe, expect, it } from 'vitest'
import { createWebConnectionRpc, randomUuid } from '../../src/transport/index.ts'
import { loadUnaryEnvelope } from '../../src/transport/fixtures.ts'
import { fakeFetch, installDoubles, jsonResponse, multipartResponse, type RecordedCall } from './doubles.ts'

const fixture = loadUnaryEnvelope()

describe('unary rpc contract (REQ-FR-WEB-TRANSPORT-1)', () => {
  it('posts_the_four_key_envelope_with_the_sliced_route_and_content_type', async () => {
    const { impl, calls } = fakeFetch([call => jsonResponse({ ...fixture.responseOk, rpcId: (JSON.parse(String(call.init.body)) as { rpcId: string }).rpcId })])
    const restore = installDoubles(impl)
    try {
      const rpc = createWebConnectionRpc()
      const result = await rpc.call('/api', 'session/list', { args: {} })
      expect(result).toEqual({ ok: true, value: { sessions: [] } })
      const call: RecordedCall = calls[0] as RecordedCall
      expect(call.route).toBe('api/session/list')
      expect(call.init.method).toBe('POST')
      expect((call.init.headers as Record<string, string>)['content-type']).toBe('application/json')
      const envelope = JSON.parse(String(call.init.body)) as Record<string, unknown>
      expect(Object.keys(envelope).sort()).toEqual(['method', 'payload', 'rpcId', 'type'])
      expect(envelope.type).toBe('client-request')
      expect(envelope.method).toBe('session/list')
      expect(envelope.payload).toEqual({ args: {} })
      expect(typeof envelope.rpcId).toBe('string')
      // The routeExamples anchor pins the slicing rule verbatim.
      for (const example of fixture.routeExamples) {
        expect(`${example.channel}/${example.endpoint}`.slice(1)).toBe(example.route)
      }
    } finally {
      restore()
    }
  })

  it('echoes_the_sent_rpcid_and_returns_the_business_value', async () => {
    const restore = installDoubles(async () => jsonResponse({}))
    try {
      // A caller cannot pin the generated uuid; the fake echoes whatever was
      // sent, which is exactly the host-side correlation rule.
      const rpc = createWebConnectionRpc((_input, init) => {
        const envelope = JSON.parse(String(init.body)) as { rpcId: string }
        return Promise.resolve(jsonResponse({ ...fixture.responseOk, rpcId: envelope.rpcId }))
      })
      const result = await rpc.call('/api', 'session/list', { args: {} })
      expect(result).toEqual({ ok: true, value: { sessions: [] } })
    } finally {
      restore()
    }
  })

  it('rejects_an_rpcid_mismatch_with_the_verbatim_message', async () => {
    const { impl } = fakeFetch([() => jsonResponse(fixture.responseOk)])
    const restore = installDoubles(impl)
    try {
      const rpc = createWebConnectionRpc()
      await expect(rpc.call('/api', 'session/list', { args: {} }))
        .rejects.toThrow(/^rpcId mismatch for session\/list: sent .+, got 8f0c2a34-5e61-4d7b-9c18-a2b4d6f8e1c0$/)
    } finally {
      restore()
    }
  })

  it('maps_a_non_2xx_to_the_verbatim_transport_failure', async () => {
    const { impl } = fakeFetch([() => jsonResponse({}, 503)])
    const restore = installDoubles(impl)
    try {
      const rpc = createWebConnectionRpc()
      await expect(rpc.call('/api', 'session/list', { args: {} }))
        .rejects.toThrow('transport failure for /api/session/list: HTTP 503')
    } finally {
      restore()
    }
  })

  it('propagates_the_failure_envelope_on_ok_false', async () => {
    const { impl } = fakeFetch([call => jsonResponse({ ...fixture.responseError, rpcId: (JSON.parse(String(call.init.body)) as { rpcId: string }).rpcId })])
    const restore = installDoubles(impl)
    try {
      const rpc = createWebConnectionRpc()
      const result = await rpc.call('/api', 'session/list', { args: {} }) as { ok: boolean, error: { code: string, message: string, details: Record<string, unknown> } }
      expect(result.ok).toBe(false)
      expect(result.error).toEqual({ code: 'gateway/bad-request', message: 'invalid args', details: { endpoint: 'session/list' } })
    } finally {
      restore()
    }
  })

  it('rejects_every_invalid_response_shape_from_the_fixture', async () => {
    for (const [name, body] of Object.entries(fixture.invalidResponses)) {
      const { impl } = fakeFetch([() => jsonResponse(body)])
      const restore = installDoubles(impl)
      try {
        const rpc = createWebConnectionRpc()
        await expect(rpc.call('/api', 'session/list', { args: {} }), `invalidResponses.${name}`)
          .rejects.toThrow(/^connection: invalid server-response/)
      } finally {
        restore()
      }
    }
  })

  it('rejects_every_invalid_target_from_the_fixture', async () => {
    const restore = installDoubles(async () => jsonResponse({}))
    try {
      const rpc = createWebConnectionRpc()
      await expect(rpc.call('/api', fixture.invalidTargets.dotDotEndpoint, { args: {} }))
        .rejects.toThrow('connection: invalid RPC target "/api/session/../secret"')
      await expect(rpc.call('/api', fixture.invalidTargets.emptySegment, { args: {} }))
        .rejects.toThrow('connection: invalid RPC target "/api/session//list"')
      await expect(rpc.call(fixture.invalidTargets.badChannel, 'session/list', { args: {} }))
        .rejects.toThrow('connection: invalid RPC target "api/session/list"')
      await expect(rpc.call('/api', fixture.invalidTargets.badSegmentChar, { args: {} }))
        .rejects.toThrow('connection: invalid RPC target "/api/session/li st"')
    } finally {
      restore()
    }
  })

  it('refills_bytes_from_multipart_attachments_down_the_declared_path', async () => {
    const metadata = {
      type: 'server-response',
      rpcId: 'match-me',
      result: { ok: true, value: { sessions: [{ id: 's-1', avatar: null }] } },
      attachments: [{ codec: 'bytes', part: 'part-0', path: ['sessions', 0, 'avatar'] }],
    }
    const bytes = new Uint8Array([1, 2, 3])
    const { impl } = fakeFetch([() => multipartResponse(metadata, { 'part-0': new Blob([bytes]) })])
    const restore = installDoubles(impl)
    try {
      const rpc = createWebConnectionRpc((_input, init) => {
        const envelope = JSON.parse(String(init.body)) as { rpcId: string }
        const body = metadata as { rpcId: string }
        return Promise.resolve(multipartResponse({ ...body, rpcId: envelope.rpcId }, { 'part-0': new Blob([bytes]) }))
      })
      const result = await rpc.call('/api', 'session/list', { args: {} }) as { ok: boolean, value: { sessions: Array<{ id: string, avatar: Uint8Array }> } }
      expect(result.ok).toBe(true)
      expect(result.value.sessions[0]?.id).toBe('s-1')
      expect(Array.from(result.value.sessions[0]?.avatar ?? [])).toEqual([1, 2, 3])
    } finally {
      restore()
    }
  })

  it('rejects_multipart_placeholders_that_are_not_null', async () => {
    const metadata = {
      type: 'server-response',
      rpcId: 'x',
      result: { ok: true, value: { blob: 'not-null' } },
      attachments: [{ codec: 'bytes', part: 'part-0', path: ['blob'] }],
    }
    const { impl } = fakeFetch([() => multipartResponse(metadata, { 'part-0': new Blob([new Uint8Array([9])]) })])
    const restore = installDoubles(impl)
    try {
      const rpc = createWebConnectionRpc()
      await expect(rpc.call('/api', 'session/list', { args: {} }))
        .rejects.toThrow('connection: invalid binary response placeholder')
    } finally {
      restore()
    }
  })

  it('rejects_multipart_with_unknown_leftover_fields', async () => {
    const metadata = {
      type: 'server-response',
      rpcId: 'x',
      result: { ok: true, value: { blob: null } },
      attachments: [{ codec: 'bytes', part: 'part-0', path: ['blob'] }],
    }
    const formData = new FormData()
    formData.append('metadata', JSON.stringify(metadata))
    formData.append('part-0', new Blob([new Uint8Array([1])]))
    formData.append('stray', new Blob([new Uint8Array([2])]))
    const response = {
      ok: true,
      status: 200,
      headers: new Map([['content-type', 'multipart/form-data']]),
      formData: async () => formData,
    } as unknown as Response
    const { impl } = fakeFetch([() => response])
    const restore = installDoubles(impl)
    try {
      const rpc = createWebConnectionRpc()
      await expect(rpc.call('/api', 'session/list', { args: {} }))
        .rejects.toThrow('connection: invalid binary response fields')
    } finally {
      restore()
    }
  })

  it('announces_an_aborted_call_on_the_carrier_cancel_route', async () => {
    const calls: { readonly route: string, readonly init: RequestInit }[] = []
    const rpc = createWebConnectionRpc((input, init) => {
      calls.push({ route: String(input), init })
      if (String(input) === 'api/rpc-cancel') return Promise.resolve(jsonResponse({}))
      return new Promise<Response>((_resolve, reject) => {
        init.signal?.addEventListener('abort', () => { reject(new DOMException('aborted', 'AbortError')) }, { once: true })
      })
    })
    const controller = new AbortController()
    const pending = rpc.call('/api', 'workspaceFiles/search', { args: { query: 'x' } }, controller.signal)
    await Promise.resolve()
    controller.abort()
    await expect(pending).rejects.toThrow(/aborted/i)
    // Let the best-effort announcement microtask run.
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect(calls.map((call) => call.route)).toEqual(['api/workspaceFiles/search', 'api/rpc-cancel'])
    const request = JSON.parse(String(calls[0]?.init.body)) as { rpcId: string }
    const cancel = calls[1] as { init: RequestInit }
    expect(cancel.init.method).toBe('POST')
    expect((cancel.init.headers as Record<string, string>)['content-type']).toBe('application/json')
    expect(JSON.parse(String(cancel.init.body))).toEqual({ rpcId: request.rpcId })
  })

  it('generates_version_4_uuids_for_wire_correlation', () => {
    for (let i = 0; i < 50; i += 1) {
      const id = randomUuid()
      expect(id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
    }
    expect(new Set(Array.from({ length: 50 }, randomUuid)).size).toBe(50)
  })
})
