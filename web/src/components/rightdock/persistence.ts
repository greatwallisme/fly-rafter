import type { LayoutState } from '../dockkit/contract/types.ts'
import type { LayoutNode } from '../dockkit/contract/types.ts'

/** Per-session layout persistence from dsh ui-sidebar-right. Undo history
 * deliberately belongs to the live window, not to durable storage.
 */
const PREFIX = 'fr.sidebar-right.v1'

interface SavedSurface {
  readonly layout: LayoutState
  readonly minted: number
}

function numberPart(value: string): number | undefined {
  const parsed = /^(?:pane|float|split|tab)([1-9][0-9]*)$/u.exec(value)?.[1]
  return parsed === undefined ? undefined : Number(parsed)
}

function validSurface(value: unknown): value is SavedSurface {
  if (typeof value !== 'object' || value === null) return false
  const candidate = value as { layout?: unknown, minted?: unknown }
  if (typeof candidate.minted !== 'number' || !Number.isInteger(candidate.minted) || candidate.minted < 0) return false
  const minted = candidate.minted
  const state = candidate.layout as LayoutState
  if (typeof state !== 'object' || state === null || typeof state.nodes !== 'object' || typeof state.tabs !== 'object') return false
  if (!['push', 'fullscreen'].includes(state.mode) || typeof state.expanded !== 'boolean') return false
  if (typeof state.rootId !== 'string' || !Array.isArray(state.floats)) return false
  const nodes = Object.entries(state.nodes) as Array<[string, LayoutNode]>
  const tabs = Object.entries(state.tabs)
  if (nodes.some(([key, entry]) => key !== entry.id || (numberPart(key) ?? Infinity) > minted)) return false
  if (tabs.some(([key, entry]) => key !== entry.id || (numberPart(key) ?? Infinity) > minted)) return false
  const visited = new Set<string>()
  const usedTabs = new Set<string>()
  const pending: Array<{ id: string, host: 'dock' | 'float' }> = [
    { id: state.rootId, host: 'dock' },
    ...state.floats.map(id => ({ id, host: 'float' as const })),
  ]
  for (const { id, host } of pending) {
    const node = nodes.find(([key]) => key === id)?.[1]
    if (visited.has(id) || node === undefined) return false
    visited.add(id)
    if (node.kind === 'split') {
      if (host !== 'dock' || !['row', 'column'].includes(node.axis)
        || node.children.length < 2 || node.children.length !== node.sizes.length
        || node.sizes.some(size => typeof size !== 'number' || size <= 0)
        || Math.abs(node.sizes.reduce((sum, size) => sum + size, 0) - 1) > 1e-9) return false
      pending.push(...node.children.map(child => ({ id: child, host })))
      continue
    }
    if (node.host !== host
      || (host === 'float' ? node.rect === undefined || node.tabs.length !== 1 : node.rect !== undefined)) return false
    if (host === 'float'
      && ![node.rect!.x, node.rect!.y, node.rect!.width, node.rect!.height].every(Number.isFinite)) return false
    if (host === 'float' && (node.rect!.width <= 0 || node.rect!.height <= 0)) return false
    if (node.tabs.length === 0 ? node.activeTabId !== undefined : !node.tabs.includes(node.activeTabId!)) return false
    for (const tab of node.tabs) {
      if (usedTabs.has(tab) || state.tabs[tab] === undefined) return false
      usedTabs.add(tab)
    }
  }
  if (visited.size !== nodes.length || usedTabs.size !== tabs.length) return false
  const active = state.nodes[state.activePaneId as keyof typeof state.nodes]
  return active?.kind === 'pane'
}

export function readSidebarLayout(sessionId: string): SavedSurface | undefined {
  if (typeof localStorage === 'undefined') return undefined
  try {
    const raw = localStorage.getItem(`${PREFIX}.${sessionId}`)
    if (raw === null) return undefined
    const envelope: unknown = JSON.parse(raw)
    if (typeof envelope !== 'object' || envelope === null || !('bySession' in envelope)) return undefined
    const candidate = envelope.bySession as Record<string, unknown>
    const saved = candidate[sessionId]
    if (validSurface(saved)) return saved
    localStorage.removeItem(`${PREFIX}.${sessionId}`)
  } catch {
    try { localStorage.removeItem(`${PREFIX}.${sessionId}`) } catch { /* Storage stays unavailable. */ }
  }
  return undefined
}

export function clearSidebarLayout(sessionId: string): void {
  if (typeof localStorage === 'undefined') return
  try { localStorage.removeItem(`${PREFIX}.${sessionId}`) } catch { /* Storage stays unavailable. */ }
}

export function writeSidebarLayout(sessionId: string, surface: SavedSurface): void {
  if (typeof localStorage === 'undefined') return
  const saved = { bySession: { [sessionId]: surface } }
  try { localStorage.setItem(`${PREFIX}.${sessionId}`, JSON.stringify(saved)) }
  catch (error) { console.error('Sidebar layout persistence failed:', error) }
}
