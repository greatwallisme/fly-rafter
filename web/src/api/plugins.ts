/** The plugin inventory api surface (W5-e-3; appendix v3 §8.5 row 12).
 *
 * `pluginInventory.list` is the one read this face consumes: the assembled
 * patch-view rows of the running profile (`fr-plugin-inventory::engine`)
 * joined with the preset registry's declared compositions (the 9g slice;
 * PRD 19.2 item 52). The reply shape is the dsh `PluginInventorySnapshot`
 * minus the fields fr cannot observe — `fiberPhase` is always `null` (no
 * cordis fibers), the display metadata is always absent, and the preset
 * rows are the boot-composed literal (no `condition`, no live fiber
 * states). The adapter never fabricates a value for a row the backend did
 * not send.
 *
 * The `pluginManager` band is not consumed here: install/remove answer the
 * structured refusal with no npm carrier (PRD 19.2 items 26/31), so this
 * build does not advertise an install affordance.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** One assembled plugin row (the dsh `PluginInventoryEntry` fr can observe). */
export interface PluginInventoryEntry {
  /** The patch row id (the loader entry id). */
  readonly entryId: string
  /** The plugin's module / crate name (`fr-web`, `fr-session`, …). */
  readonly moduleName: string
  /** The literal `disabled` value of the winning patch row. */
  readonly enabled: boolean
  /** Always `null`: fr has no cordis fiber lifecycle. */
  readonly fiberPhase: null
}

/** One agent-preset composition row (the dsh `AgentPresetPluginRow` fr
 * observable shape: the boot-composed literal — no `condition`, no
 * `fiberPhase`). */
export interface AgentPresetPluginRow {
  /** Composition row id, or null when the row declares none. */
  readonly entryId: string | null
  /** Module specifier the row names. */
  readonly moduleName: string
  /** Effective enablement, including disabled ancestor groups. */
  readonly enabled: boolean
}

/** One agent-preset group (the dsh `AgentPresetPluginGroup`; the
 * `pluginInventory.list` join projects the registry's declared
 * compositions — PRD 19.2 item 52). */
export interface PluginAgentPresetGroup {
  readonly id: string
  /** Display name the preset published; a reader falls back to the id. */
  readonly name?: string
  /** Whether a session naming no preset composes this one. */
  readonly isDefault?: boolean
  /** Why this preset's rows cannot be read; absent when rows answer. */
  readonly broken?: string
  /** Plugin rows in composition order; empty when the preset is broken. */
  readonly rows: readonly AgentPresetPluginRow[]
}

/** The complete inventory snapshot (the dsh `PluginInventorySnapshot`). */
export interface PluginInventorySnapshot {
  readonly entries: readonly PluginInventoryEntry[]
  readonly agentPresets: readonly PluginAgentPresetGroup[]
}

/** Read the assembled plugin inventory (the `pluginInventory.list` face). */
export async function pluginInventoryList(rpc: RpcCaller): Promise<PluginInventorySnapshot> {
  const value = await callApi<PluginInventorySnapshot>(rpc, 'pluginInventory/list', {})
  return {
    entries: Array.isArray(value.entries) ? value.entries : [],
    agentPresets: Array.isArray(value.agentPresets) ? value.agentPresets : [],
  }
}

/** Whether one row matches a search query (module name or entry id, the dsh
 * `matches` minus the localized title/description fr does not carry). The
 * query is trimmed and lowercased; an empty query matches every row. */
export function inventoryMatches(entry: PluginInventoryEntry, query: string): boolean {
  const needle = query.trim().toLowerCase()
  if (needle === '') return true
  return entry.moduleName.toLowerCase().includes(needle)
    || entry.entryId.toLowerCase().includes(needle)
}

/** The per-row count summary the section header shows (the sample's
 * `N 行 · M 启用` line): the total rows and how many are enabled. */
export function inventoryCounts(entries: readonly PluginInventoryEntry[]): { total: number, enabled: number } {
  return {
    total: entries.length,
    enabled: entries.filter((entry) => entry.enabled).length,
  }
}

/** One `pluginManager` change result (the dsh `ChangeResult` fr shape). */
export interface PluginManagerChangeResult {
  readonly changed: boolean
  readonly application: string
  readonly stage?: string
  readonly target?: string
  readonly enabled?: boolean
  readonly restartReason?: string
  readonly nextStep?: string
  readonly error?: { readonly code?: string, readonly diagnostic?: string }
}

/** Enable or disable one profile plugin row (the `pluginManager.setPluginEnabled`
 * face; the live host reconcile answers `application: "applied"` when the row
 * took effect without a restart). */
export async function pluginManagerSetPluginEnabled(
  rpc: RpcCaller,
  id: string,
  enabled: boolean,
): Promise<PluginManagerChangeResult> {
  return callApi<PluginManagerChangeResult>(rpc, 'pluginManager/setPluginEnabled', { id, enabled })
}
