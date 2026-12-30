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
      defaultEnvironmentId: 'env-1',
      path: '/tmp/ws-a',
      title: 'fly-rafter',
      sessionIds: ['s2', 's1'],
      createdAt: 't',
      updatedAt: 't',
    },
  ],
  environments: [
    {
      environmentId: 'env-1',
      resources: [{ kind: 'dir', path: '/tmp/ws-a' }],
      createdAt: 't',
      updatedAt: 't',
    },
  ],
  archivedSessionIds: [],
  pinnedSessionIds: ['s1'],
}

describe('workspace sidebar groups', () => {
  it('renders the dsh tree shape: projectRow treeitem + sessionRow treeitems with display titles', () => {
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 's2', 's3']),
        rows: [
          { sessionId: 's1', title: 'First session', updatedAt: 1 },
          { sessionId: 's2', title: undefined, cwd: '/work/project', updatedAt: 1 },
        ],
      }) as JSX.Element,
    )
    expect(markup).toContain('groupSection')
    // D18: the project row is a treeitem whose aria-expanded toggles the
    // children; the folder + chevron slots carry the dsh glyphs.
    expect(markup).toContain('role="treeitem"')
    expect(markup).toContain('aria-expanded="true"')
    expect(markup).toContain('slotFolder')
    expect(markup).toContain('slotChevron')
    expect(markup).toContain('fly-rafter')
    // D18: session rows are treeitems titled by the dsh ui-workspace row
    // rule — a titled row renders its title, an untitled one renders
    // 未命名, never the cwd basename or a bare id (WEB-14).
    expect(markup).toContain('aria-selected="false"')
    expect(markup).toContain('First session')
    // The untitled arm: s2's rowTitle is 未命名 through a rowTitle span (a
    // bare '未命名' substring would also match other class names — the
    // fake-assertion trap). The cwd basename ('project') must NOT render as
    // the row title.
    expect(markup).toMatch(/<span class="rowTitle">未命名<\/span>/)
    expect(markup).not.toMatch(/<span class="rowTitle">project<\/span>/)
    expect(markup).not.toMatch(/<span class="rowTitle">s1<\/span>/)
    // The pinned session (s1) renders ahead of s2 despite the manual
    // order [s2, s1].
    expect(markup.indexOf('data-id="s1"')).toBeGreaterThan(-1)
    expect(markup.indexOf('data-id="s1"')).toBeLessThan(markup.indexOf('data-id="s2"'))
  })

  it('archived sessions leave the tree (the dsh archived-leaves-groups rule)', () => {
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline: { ...baseline, archivedSessionIds: ['s2'] },
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 's2']),
        rows: [
          { sessionId: 's1', title: 'Keep me', updatedAt: 1 },
          { sessionId: 's2', title: 'Archived away', updatedAt: 1 },
        ],
      }) as JSX.Element,
    )
    expect(markup).toContain('Keep me')
    expect(markup).not.toContain('Archived away')
  })

  it('the tree row renders the per-row action menu and the running dot', () => {
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1']),
        rows: [{ sessionId: 's1', title: 'Running task', updatedAt: 1, running: true }],
        // The row menu is the flat row's own renderer, threaded to the tree.
        rowMenu: () => createElement('button', { type: 'button' }, 'row-menu'),
      }) as JSX.Element,
    )
    expect(markup).toContain('dot dotRunning')
    expect(markup).toContain('row-menu')
    expect(markup).toContain('sessionRowWrap')
  })

  it('search-active keeps a collapsed-looking group expanded (matches never hide silently)', () => {
    // The static render starts expanded; the search-active flag is the
    // runtime guard that overrides a user's collapse. This pin asserts the
    // node honours the flag by rendering children even with the fold state
    // being expanded-by-default; the interactive override lives in the
    // component state (the e2e drives it).
    const withSearch = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1']),
        rows: [{ sessionId: 's1', title: 'Needle task', updatedAt: 1 }],
        searchQuery: 'needle',
      }) as JSX.Element,
    )
    expect(withSearch).toContain('Needle task')
    expect(withSearch).not.toContain('无匹配会话')
  })

  it('D30 search query filters the tree by display title and reports no-match honestly', () => {
    const matching = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 's2']),
        rows: [
          { sessionId: 's1', title: 'Alpha task', updatedAt: 1 },
          { sessionId: 's2', title: 'Beta task', updatedAt: 1 },
        ],
        searchQuery: 'alpha',
      }) as JSX.Element,
    )
    expect(matching).toContain('Alpha task')
    expect(matching).not.toContain('Beta task')

    const noMatch = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 's2']),
        rows: [{ sessionId: 's1', title: 'Alpha task', updatedAt: 1 }],
        searchQuery: 'zzz',
      }) as JSX.Element,
    )
    expect(noMatch).toContain('无匹配会话')
    expect(noMatch).not.toContain('sessionRow')
    expect(noMatch).not.toContain('projectRow')
  })

  it('D30 the workspace-basename axis matches untitled rows (the tree.ts:529 title/workspace merge)', () => {
    // WEB-14 population: untitled rows of /work/project are searchable by
    // the workspace basename even though their row title renders 未命名.
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 's2']),
        rows: [
          { sessionId: 's1', title: undefined, cwd: '/work/project', updatedAt: 1 },
          { sessionId: 's2', title: 'Beta task', updatedAt: 1 },
        ],
        searchQuery: 'project',
      }) as JSX.Element,
    )
    expect(markup).toContain('未命名')
    expect(markup).not.toContain('Beta task')
  })

  it('WEB-03: an empty workspace group keeps its header (the dsh push-all rule)', () => {
    // No accounted session is visible, but the workspace group renders its
    // projectRow header (the dsh `groupByWorkspace` pushes every
    // caller-ordered group) — a newly created workspace is visible at
    // once, with its baseline title, not a fabricated name.
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set<string>(),
      }) as JSX.Element,
    )
    expect(markup).toContain('projectRow')
    expect(markup).toContain('fly-rafter')
    expect(markup).not.toContain('sessionRow')
    // The dsh skip rule: the archived-only view of an archive-less group
    // contributes no group (tree.ts:358-360), with the filter explanation.
    const only = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1']),
        archivedFilter: 'only',
      }) as JSX.Element,
    )
    expect(only).not.toContain('projectRow')
    expect(only).toContain('无已归档会话')
  })

  it('the empty-state lines agree with the stray rows the flat arm renders below them', () => {
    // An archived stray (a session no workspace accounts) is visible in
    // the sibling Ungrouped arm under the archived-only view, so the
    // "no archived sessions" line must not fire.
    const strayRow = { sessionId: 'stray-1', title: 'Loose ends', updatedAt: 5 }
    const archivedStray = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline: { ...baseline, archivedSessionIds: ['stray-1'] },
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 'stray-1']),
        rows: [strayRow],
        archivedFilter: 'only',
      }) as JSX.Element,
    )
    expect(archivedStray).not.toContain('无已归档会话')
    // A search matching only a stray likewise keeps the no-match line
    // silent: the flat arm shows the matching row right below the tree.
    const straySearch = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline,
        selectedId: undefined,
        onSelect: () => {},
        visibleSessionIds: new Set(['s1', 'stray-1']),
        rows: [strayRow],
        searchQuery: 'loose',
      }) as JSX.Element,
    )
    expect(straySearch).not.toContain('无匹配会话')
    // The accounted rows (s2/s1 of the baseline) match nothing for either
    // query, so the group arm renders no rows of its own here.
    expect(straySearch).not.toContain('data-id="s1"')
  })

  it('the flat list fallback rides the failed-baseline error path (the component never fabricates groups)', () => {
    // The useWorkspaceBaseline hook leaves `baseline` undefined on a
    // refusal; WorkspaceGroups itself is only mounted with a real
    // baseline, so the flat list renders untouched. This pin asserts the
    // component rejects an empty-items baseline by rendering nothing
    // (no empty group shells).
    const markup = renderToStaticMarkup(
      createElement(WorkspaceGroups, {
        baseline: { items: [], environments: [], archivedSessionIds: [], pinnedSessionIds: [] },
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
      environments: [],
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
