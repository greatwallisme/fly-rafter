/** Subagent read-face pins (W5-e-2; vitest, the web gate owns the TS face).
 *
 * Two faces are pinned here:
 *
 * - the catalogue decoder and activity join, which turn the relay's
 *   `subagentCatalog` wire value into rows (a shape this build now actually
 *   receives, because the registry serves the owner-side view);
 * - the read-only composer decision, which is the only gate that keeps a child
 *   from taking normal input.
 *
 * Render assertions run through `react-dom/server` (the web toolchain carries
 * no DOM environment: the W1-e-1 judgment).
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  catalogueOf,
  joinActivity,
  rowLabel,
  type SubagentCatalogEntry,
} from '../../src/api/subagents.ts'
import { sessionAddressOf } from '../../src/api/rpc.ts'
import { SubagentReadOnlyComposer } from '../../src/components/SubagentLineage.tsx'

describe('subagent_catalogue_decoding', () => {
  it('decodes the wire rows the registry view serves', () => {
    const wire = [
      { id: 'child-a', createdAt: 10, mode: 'continuable', label: 'worker' },
      { id: 'child-b', createdAt: 20, mode: 'one-shot' },
      { id: 'child-c', createdAt: 30, mode: 'external' },
    ]
    expect(catalogueOf(wire)).toEqual(wire)
  })

  it('treats an absent or undecodable value as capability absence', () => {
    expect(catalogueOf(undefined)).toBeUndefined()
    // The pre-view host fold shape must never decode as a catalogue: its
    // `head` chunk list is internal state, not rows.
    expect(catalogueOf({ inheritedEventCount: 0, head: { values: [] } })).toBeUndefined()
    // A malformed row is ALSO capability absence: reporting it as an empty
    // catalogue would claim "no children" while the log lists them.
    expect(catalogueOf([{ id: 'x' }])).toBeUndefined()
    expect(catalogueOf([{ id: 'x', createdAt: 1, mode: 'bogus' }])).toBeUndefined()
    expect(catalogueOf([{ id: 'ok', createdAt: 1, mode: 'one-shot' }, { id: 'bad' }]))
      .toBeUndefined()
  })

  it('joins activity from the session list and labels fall back to the id', () => {
    const entries: readonly SubagentCatalogEntry[] = [
      { id: 'a', createdAt: 1, mode: 'continuable', label: 'worker' },
      { id: 'b', createdAt: 2, mode: 'one-shot' },
    ]
    const rows = joinActivity(entries, (id) => (id === 'a' ? true : undefined))
    expect(rows[0]?.activity).toBe('running')
    expect(rows[1]?.activity).toBe('inactive')
    expect(rowLabel(rows[0]!)).toBe('worker')
    expect(rowLabel(rows[1]!)).toBe('b')
  })
})

describe('read_only_composer', () => {
  it('explains each reason verbatim', () => {
    const oneShot = renderToStaticMarkup(
      createElement(SubagentReadOnlyComposer, { reason: 'one-shot' }),
    )
    expect(oneShot).toContain('subagentComposer')
    expect(oneShot).toContain('子代理')
    expect(oneShot).toContain('一次性任务不支持后续消息')
    const unknown = renderToStaticMarkup(
      createElement(SubagentReadOnlyComposer, { reason: 'unknown' }),
    )
    expect(unknown).toContain('读取子会话后才能确定是否可继续')
    const offline = renderToStaticMarkup(
      createElement(SubagentReadOnlyComposer, { reason: 'parent-unavailable' }),
    )
    expect(offline).toContain('父会话当前不在线')
  })
})

describe('subagent_address', () => {
  it('addresses a child through its durable parent', () => {
    // The read faces reject a plain address on a child (`session/agent-busy`,
    // "use subagent delivery for this child session"), so selecting a child
    // must build the subagent shape or its timeline never loads.
    expect(sessionAddressOf({ sessionId: 'root' })).toEqual({
      kind: 'session',
      sessionId: 'root',
    })
    expect(sessionAddressOf({
      sessionId: 'child',
      origin: 'subagent',
      parentSessionId: 'root',
    })).toEqual({
      kind: 'subagent',
      childSessionId: 'child',
      parentSessionId: 'root',
      mode: 'unknown',
    })
    // A child row without its parent cannot be addressed: no invented parent.
    expect(sessionAddressOf({ sessionId: 'orphan', origin: 'subagent' })).toEqual({
      kind: 'session',
      sessionId: 'orphan',
    })
  })
})
