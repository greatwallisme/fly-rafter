/** The changes-summary read contract: a missing in-memory summary answers
 * 204 (fr deviation, PRD 19.2 条 59) or 404 and both map to `missing`; a
 * 200 summary decodes through the strict five-field guard. */

import { describe, expect, it } from 'vitest'
import { fetchChangesSummary } from '../../src/api/deliverables.ts'

describe('changes summary read', () => {
  it('treats 204 and 404 as missing', async () => {
    const missing204 = await fetchChangesSummary('s1', 1, async () => new Response(null, { status: 204 }))
    expect(missing204).toBe('missing')
    const missing404 = await fetchChangesSummary('s1', 1, async () => new Response('nope', { status: 404 }))
    expect(missing404).toBe('missing')
  })

  it('decodes a 200 summary', async () => {
    const summary = await fetchChangesSummary('s1', 1, async () => new Response(JSON.stringify({
      turn: 1, files: [], total: 0, added: 0, deleted: 0,
    }), { status: 200, headers: { 'content-type': 'application/json' } }))
    expect(summary).toEqual({ turn: 1, files: [], total: 0, added: 0, deleted: 0 })
  })
})
