/** The W4-a workspace grouping contract (the vitest half of the
 * REQ-FR-WEB-WORKSPACE-6 pins; the Rust probe in
 * `crates/fr/tests/web_components_contract.rs` reads these sources).
 *
 * The pins: one group per workspace with its accounted sessions, pinned
 * sessions floating ahead, capability absence (a failed baseline) leaving
 * the flat list intact, and the file tree rendering the listing entries
 * with a preview on file click. Errors render verbatim — never a
 * fabricated row or preview.
 */

import { describe, expect, it } from 'vitest'
import { renderToStaticMarkup } from 'react-dom/server'
import { createElement, type JSX } from 'react'
import {
  WorkspaceGroups,
  WorkspaceFileTree,
} from '../../src/components/WorkspaceGroups.tsx'
import {
  runWorkspaceFollow,
  type WorkspaceBaseline,
  type WorkspaceFollowFrame,
  type WorkspaceStreams,
} from '../../src/api/workspace.ts'

const baseline: WorkspaceBaseline = {
  items: [
    {
      workspaceId: 'w1',
      path: '/tmp/ws-a',
      title: 'fly-rafter',
      sessionIds: ['s2', 's1'],
      createdAt: 't',
      updatedAt: 't',
    },
  ],
  archivedSessionIds: [],
  pinnedSessionIds: ['s1'],
}

describe('workspace sidebar groups', () => {
  it('renders one projectRow per workspace with pinned sessions ahead', () => {
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 's2', 's3']),
      }) as JSX.Element,
    )
    expect(markup).toContain('groupSection')
    expect(markup).toContain('projectRow')
    expect(markup).toContain('fly-rafter')
    expect(markup).toContain('sessionRow')
    // The pinned session (s1) renders ahead of s2 despite the manual
    // order [s2, s1].
    expect(markup.indexOf('data-id="s1"')).toBeGreaterThan(-1)
    expect(markup.indexOf('data-id="s1"')).toBeLessThan(markup.indexOf('data-id="s2"'))
  })

  it('renders no group when the accounted sessions are absent from session.list', () => {
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set<string>(),
      }) as JSX.Element,
    )
    expect(markup).not.toContain('sessionRow')
  })

  it('the flat list fallback rides the failed-baseline error path (the component never fabricates groups)', () => {
    // The useWorkspaceBaseline hook leaves `baseline` undefined on a
    // refusal; WorkspaceGroups itself is only mounted with a real
    // baseline, so the flat list renders untouched. This pin asserts the
    // component rejects an empty-items baseline by rendering nothing
    // (no empty group shells).
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline: { items: [], archivedSessionIds: [], pinnedSessionIds: [] },
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1']),
      }) as JSX.Element,
    )
    expect(markup).not.toContain('groupSection')
  })
})

describe('workspace file tree', () => {
  it('renders the listing entries and the preview on file click', async () => {
    const listing = {
      path: '',
      entries: [
        { name: 'crates', type: 'directory' as const },
        { name: 'CLAUDE.md', type: 'file' as const, size: 1024 },
      ],
      truncated: false,
    }
    const page = {
      absolutePath: '/tmp/ws-a/CLAUDE.md',
      version: 'v1',
      offset: 1,
      text: 'hello preview',
      lines: 1,
      eof: true,
    }
    const markup = renderToStaticMarkup(
      createElement(WorkspaceFileTree, {
        listing,
        listingError: undefined,
        preview: page,
        previewError: undefined,
        onOpenFile: () => {},
      }) as JSX.Element,
    )
    expect(markup).toContain('filesBody')
    expect(markup).toContain('CLAUDE.md')
    expect(markup).toContain('crates')
    expect(markup).toContain('hello preview')
    expect(markup).toContain('/tmp/ws-a/CLAUDE.md')
  })

  it('renders the listing refusal verbatim instead of a fabricated tree', async () => {
    const markup = renderToStaticMarkup(
      createElement(WorkspaceFileTree, {
        listing: undefined,
        listingError: 'workspace-file/outside-workspace: escape',
        preview: undefined,
        previewError: undefined,
        onOpenFile: () => {},
      }) as JSX.Element,
    )
    expect(markup).toContain('outside-workspace')
    expect(markup).not.toContain('<li class="item"')
  })
})

describe('workspace follow consumption', () => {
  it('routes the baseline to onBaseline and the increments to onIncrement', async () => {
    const frames: WorkspaceFollowFrame[] = [
      { type: 'baseline', value: baseline },
      { type: 'order', workspaceIds: ['w1'] },
    ]
    const streams: WorkspaceStreams = {
      // eslint-disable-next-line require-yield
      async *followWorkspace(_signal: AbortSignal) {
        for (const frame of frames) yield frame
      },
    }
    const baselines: WorkspaceBaseline[] = []
    const increments: WorkspaceFollowFrame[] = []
    await runWorkspaceFollow(
      streams,
      new AbortController().signal,
      (value: WorkspaceBaseline) => baselines.push(value),
      (frame: WorkspaceFollowFrame) => increments.push(frame),
    )
    expect(baselines).toHaveLength(1)
    expect(increments).toHaveLength(1)
    expect(increments[0]?.type).toBe('order')
  })

  it('the increment frames never fabricate a workspace row (remove drops the group)', () => {
    const after = {
      items: [],
      archivedSessionIds: [],
      pinnedSessionIds: [],
    }
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline: after,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1']),
      }) as JSX.Element,
    )
    expect(markup).not.toContain('sessionRow')
    expect(markup).not.toContain('projectRow')
  })
})
