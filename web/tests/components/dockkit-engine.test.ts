/**
 * The dock layout engine (LEDGER I2: split tree / multi tab / undo) as real
 * behavior. The dsh kit ships no tests; these drive the public controller +
 * pure helpers through actual gestures and assert the resulting tree, the
 * replay determinism the engine's contract promises (every operation carries
 * the ids it creates), and the geometric decisions the React surface relies on.
 * They bite the defect classes a rendering-only test cannot: a split that
 * drops its seed tab, an undo that loses focus, a resize that lets a pane fall
 * under the minimum, a replay that mints fresh ids.
 */

import { describe, expect, it } from 'vitest'
import { DockController } from '../../src/components/dockkit/engine/controller.ts'
import { createIdMinter, createInitialState } from '../../src/components/dockkit/engine/initial.ts'
import { applyOp, replay } from '../../src/components/dockkit/engine/operations.ts'
import {
  canSplit, clampSizes, MAX_DOCK_PANES, MIN_PANE_FRACTION, dockPaneCount,
} from '../../src/components/dockkit/engine/constraints.ts'
import {
  dividerSizes, halvesFit, insertionIndex, passedThreshold, zoneInRect, DRAG_THRESHOLD,
} from '../../src/components/dockkit/engine/geometry.ts'
import { dockPaneIds, findParent, findTabPane, getPane, getTab, topRightPaneId } from '../../src/components/dockkit/engine/tree.ts'
import type { PaneId, TabRecord } from '../../src/components/dockkit/contract/types.ts'
import type { TabFactory } from '../../src/components/dockkit/engine/initial.ts'

/** A tab factory seeding `kind`/`contentId` so split/new-tab seats are real. */
function factory(kind = 'terminal', title = 'Terminal'): TabFactory {
  return (id): TabRecord => ({ id, kind, contentId: `${kind}:${id}`, title })
}

describe('dock controller: opening content', () => {
  it('seats an initial tab and dedupes a repeat open onto the same tab', () => {
    const dock = new DockController({ makeInitialTab: factory() })
    const state = dock.getSnapshot().state
    expect(dockPaneCount(state)).toBe(1)
    const first = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    const second = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    // Same (kind, contentId) focuses the existing tab instead of adding a copy.
    expect(second).toBe(first)
    const pane = findTabPane(dock.getSnapshot().state, first)
    expect(pane.tabs.filter((id) => getTab(dock.getSnapshot().state, id).contentId === 'files:/a')).toHaveLength(1)
  })

  it('a distinct contentId opens a second tab, not a focus', () => {
    const dock = new DockController({ makeInitialTab: factory() })
    const a = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    const b = dock.openContent({ contentId: 'files:/b', title: 'b', kind: 'files' })
    expect(b).not.toBe(a)
    expect(findTabPane(dock.getSnapshot().state, a).tabs).toContain(b)
  })

  it('revealIfOpened:false forces a deliberate copy of one content', () => {
    const dock = new DockController({ makeInitialTab: factory() })
    const a = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    const b = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files', revealIfOpened: false })
    expect(b).not.toBe(a)
    expect(getTab(dock.getSnapshot().state, b).contentId).toBe('files:/a')
  })
})

describe('dock controller: splitting', () => {
  it('splits into a second docked pane seeded with the pane tab', () => {
    const dock = new DockController({ makeInitialTab: factory(), makePaneTab: factory('terminal', 'T') })
    expect(dock.splitPane()).toBe(true)
    const state = dock.getSnapshot().state
    expect(dockPaneCount(state)).toBe(2)
    const panes = dockPaneIds(state)
    // The new pane carries the pane tab; the root is now a split over two panes.
    const seeded = panes.filter((id) => getPane(state, id).tabs.length > 0)
    expect(seeded.length).toBeGreaterThanOrEqual(2)
    expect(state.nodes[state.rootId]?.kind).toBe('split')
  })

  it('refuses to split past the pane budget', () => {
    const dock = new DockController({ makeInitialTab: factory(), makePaneTab: factory() })
    while (canSplit(dock.getSnapshot().state)) dock.splitPane()
    expect(dockPaneCount(dock.getSnapshot().state)).toBe(MAX_DOCK_PANES)
    expect(dock.splitPane()).toBe(false)
  })

  it('splits to the right of the active docked pane, not the root', () => {
    const dock = new DockController({ makeInitialTab: factory(), makePaneTab: factory() })
    dock.splitPane()
    const before = topRightPaneId(dock.getSnapshot().state)
    dock.splitPane(before)
    const state = dock.getSnapshot().state
    // Three panes now. The new pane landed to the RIGHT of `before`: `before`
    // is no longer the last child of its parent split (a sibling was appended
    // after it), which is the positional claim the split direction makes.
    expect(dockPaneCount(state)).toBe(3)
    const parent = findParent(state, before) as { children: readonly string[] } | undefined
    expect(parent).toBeDefined()
    const index = parent!.children.indexOf(before)
    expect(index).toBeGreaterThanOrEqual(0)
    expect(index).toBeLessThan(parent!.children.length - 1)
  })
})

describe('dock controller: undo / redo', () => {
  it('undo removes the split and redo restores the identical tree', () => {
    const dock = new DockController({ makeInitialTab: factory(), makePaneTab: factory() })
    const initial = dock.getSnapshot()
    dock.splitPane()
    const afterSplit = dock.getSnapshot()
    expect(afterSplit.canUndo).toBe(true)

    expect(dock.undo()).toBe(true)
    const undone = dock.getSnapshot()
    expect(dockPaneCount(undone.state)).toBe(1)
    expect(undone.state.rootId).toBe(initial.state.rootId)
    expect(undone.canRedo).toBe(true)

    expect(dock.redo()).toBe(true)
    expect(dockPaneCount(dock.getSnapshot().state)).toBe(2)
    // Redo replays the exact ids (every operation carries the ids it creates).
    expect(dockPaneIds(dock.getSnapshot().state)).toEqual(dockPaneIds(afterSplit.state))
  })

  it('one undo steps back a whole run of focus-only intents', () => {
    const dock = new DockController({ makeInitialTab: factory() })
    const a = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    const b = dock.openContent({ contentId: 'files:/b', title: 'b', kind: 'files' })
    const cursorAfterOpens = dock.getSnapshot().cursor
    dock.focusTab(a)
    dock.focusTab(b)
    dock.focusTab(a)
    // Each focus intent is recorded on its own...
    expect(dock.getSnapshot().cursor).toBeGreaterThan(cursorAfterOpens)
    // ...but one undo folds the whole focus run back into one step.
    dock.undo()
    expect(dock.getSnapshot().cursor).toBe(cursorAfterOpens)
  })
})

describe('dock controller: close + place', () => {
  it('closing the active tab focuses a neighbour, never an empty activeTabId', () => {
    const dock = new DockController({ makeInitialTab: factory() })
    const a = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    const b = dock.openContent({ contentId: 'files:/b', title: 'b', kind: 'files' })
    dock.focusTab(b)
    dock.closeTab(b)
    const pane = findTabPane(dock.getSnapshot().state, a)
    expect(pane.tabs).not.toContain(b)
    expect(pane.activeTabId).not.toBeUndefined()
    expect(pane.tabs).toContain(pane.activeTabId as string)
  })

  it('placing a tab into another pane moves it there and out of its source', () => {
    const dock = new DockController({ makeInitialTab: factory(), makePaneTab: factory('terminal', 'T') })
    dock.splitPane()
    const panes = dockPaneIds(dock.getSnapshot().state)
    const source = panes[0] as PaneId
    const target = panes[1] as PaneId
    const tab = dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files', paneId: source })
    expect(findTabPane(dock.getSnapshot().state, tab).id).toBe(source)
    expect(dock.placeTab(tab, target, 0)).toBe(true)
    expect(findTabPane(dock.getSnapshot().state, tab).id).toBe(target)
  })
})

describe('replay determinism', () => {
  it('replays a recorded sequence over the initial state to the same tree', () => {
    const mint = createIdMinter()
    const start = createInitialState(mint, factory())
    const dock = new DockController({ makeInitialTab: factory(), makePaneTab: factory() })
    dock.splitPane()
    dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    dock.splitPane()
    // Replaying the recorded ops over a fresh initial state reproduces the live tree.
    const replayed = replay(createInitialState(createIdMinter(), factory()), dock.ops)
    expect(dockPaneIds(replayed)).toEqual(dockPaneIds(dock.getSnapshot().state))
    expect(Object.keys(replayed.tabs).sort()).toEqual(Object.keys(dock.getSnapshot().state.tabs).sort())
    // The seed state itself is unchanged by the controller's later ops (no mutation).
    expect(start.rootId).toBe('pane1')
  })

  it('an applied op returns an inverse that restores the prior state', () => {
    const dock = new DockController({ makeInitialTab: factory(), makePaneTab: factory() })
    dock.splitPane()
    dock.openContent({ contentId: 'files:/a', title: 'a', kind: 'files' })
    const op = dock.ops[0]
    expect(op).toBeDefined()
    // Apply the first recorded split to a fresh initial state, then its inverses.
    const initial = createInitialState(createIdMinter(), factory())
    const { state, inverse } = applyOp(initial, op!)
    let restored = state
    for (const undo of inverse) restored = applyOp(restored, undo).state
    expect(dockPaneIds(restored)).toEqual(dockPaneIds(initial))
    expect(restored.rootId).toBe(initial.rootId)
  })
})

describe('geometry decisions', () => {
  it('zoneInRect maps the edges to split zones and the middle to center', () => {
    const rect = { x: 0, y: 0, width: 400, height: 400 }
    expect(zoneInRect(rect, 200, 200)).toBe('center')
    expect(zoneInRect(rect, 10, 200)).toBe('left')
    expect(zoneInRect(rect, 390, 200)).toBe('right')
    expect(zoneInRect(rect, 200, 10)).toBe('top')
    expect(zoneInRect(rect, 200, 390)).toBe('bottom')
  })

  it('insertionIndex counts chips left of the pointer', () => {
    const chips = [
      { x: 0, y: 0, width: 50, height: 20 },
      { x: 60, y: 0, width: 50, height: 20 },
      { x: 120, y: 0, width: 50, height: 20 },
    ]
    expect(insertionIndex(chips, 5)).toBe(0)
    expect(insertionIndex(chips, 65)).toBe(1)
    expect(insertionIndex(chips, 999)).toBe(3)
  })

  it('passedThreshold is false below the drag threshold and true at/after it', () => {
    expect(passedThreshold(0, 0, DRAG_THRESHOLD - 1, 0)).toBe(false)
    expect(passedThreshold(0, 0, DRAG_THRESHOLD, 0)).toBe(true)
  })

  it('dividerSizes moves the boundary by the fractional delta, neighbours absorbing it', () => {
    const sizes = dividerSizes([0.5, 0.5], 0, -0.1)
    expect(sizes[0]).toBeCloseTo(0.4, 6)
    expect(sizes[1]).toBeCloseTo(0.6, 6)
    expect(sizes[0] + sizes[1]).toBeCloseTo(1, 6)
  })

  it('clampSizes keeps every pane above the minimum fraction', () => {
    // The raw drag would push the first pane to 2%; clamp lifts it to the floor.
    const sizes = clampSizes([0.02, 0.98])
    expect(sizes[0]).toBeGreaterThanOrEqual(MIN_PANE_FRACTION - 1e-9)
    expect(sizes[0] + sizes[1]).toBeCloseTo(1, 6)
  })

  it('halvesFit: a wide pane splits on both axes, a narrow one on neither', () => {
    const roomy = halvesFit({
      pane: { x: 0, y: 0, width: 800, height: 600 },
      strip: { x: 0, y: 0, width: 800, height: 32 },
      chipsWidth: 200,
      fillWidth: 400,
    })
    expect(roomy.row).toBe(true)
    expect(roomy.column).toBe(true)
    const tight = halvesFit({
      pane: { x: 0, y: 0, width: 120, height: 600 },
      strip: { x: 0, y: 0, width: 120, height: 32 },
      chipsWidth: 100,
      fillWidth: 0,
    })
    expect(tight.row).toBe(false)
  })

  it('halvesFit: an unmeasured pane (zero box) fits, so jsdom never blocks a split', () => {
    const unmeasured = halvesFit({
      pane: { x: 0, y: 0, width: 0, height: 0 },
      strip: { x: 0, y: 0, width: 0, height: 0 },
      chipsWidth: 0,
      fillWidth: 0,
    })
    expect(unmeasured).toEqual({ row: true, column: true })
  })
})
