/** The agent-preset selection api surface (9g; the dsh
 * `ui-agent-preset` client stores' reads and writes).
 *
 * The roster reads `agentPresets/remoteExportList`; the declared
 * compositions (the plugin-inventory settings view) read
 * `agentPresets/compositionInventory`; a running session's switch rides
 * `agentPresets/select`. The default-preset write is the settings
 * namespace `agent-preset-registry`'s `selected-default` field — the
 * dsh `writeDefaultPreset` (`settings.update` over
 * `AGENT_PRESET_SETTINGS_NS`) — with the deployment `default` carried
 * back in the patch: fr composes an override row's config wholesale
 * (fr-config `compose`), so a lone `{selected-default}` patch would
 * strip the bundle's `default` key off the row at the next boot.
 */

import { callApi } from './rpc.ts'
import { settingsDescribe, settingsUpdate } from './settings.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The settings namespace the default-preset write targets (the dsh
 * `AGENT_PRESET_SETTINGS_NS`; fr keeps the dsh row id verbatim). */
export const AGENT_PRESET_SETTINGS_NS = 'agent-preset-registry'

/** One roster entry (the dsh `AgentPresetRoster.presets` row). */
export interface AgentPresetRow {
  /** Stable preset id. */
  readonly id: string
  /** Display name the preset published; absent falls back to the id. */
  readonly name?: string
  /** One sentence on what the preset is for. */
  readonly description?: string
  /** Whether a session naming no preset composes this one. */
  readonly isDefault?: boolean
  /** Why this preset is unusable; absent when the declaration passed. */
  readonly broken?: string
}

/** The roster answer (the dsh `AgentPresetRoster`). */
export interface AgentPresetRoster {
  readonly presets: readonly AgentPresetRow[]
}

/** One composition row (the dsh `AgentPresetPluginRow` fr shape). */
export interface AgentPresetCompositionRow {
  readonly entryId: string | null
  readonly moduleName: string
  readonly enabled: boolean
}

/** One declared composition (the dsh `AgentPresetPluginGroup`). */
export interface AgentPresetComposition {
  readonly id: string
  readonly name?: string
  readonly isDefault: boolean
  readonly broken?: string
  readonly rows: readonly AgentPresetCompositionRow[]
}

/** Read the selection roster (the dsh `agentPresets.list` remote). */
export async function agentPresetRoster(rpc: RpcCaller, signal?: AbortSignal): Promise<AgentPresetRoster> {
  const value = await callApi<AgentPresetRoster>(rpc, 'agentPresets/remoteExportList', {}, signal)
  return { presets: Array.isArray(value.presets) ? value.presets : [] }
}

/** Read the declared compositions (the dsh `compositionInventory`). */
export async function agentPresetCompositions(rpc: RpcCaller, signal?: AbortSignal): Promise<readonly AgentPresetComposition[]> {
  const value = await callApi<{ agentPresets?: readonly AgentPresetComposition[] }>(
    rpc,
    'agentPresets/compositionInventory',
    {},
    signal,
  )
  return Array.isArray(value.agentPresets) ? value.agentPresets : []
}

/** Switch one session's preset (the dsh `agentPresets.select` remote);
 * resolves to the committed id, or raises the registry's refusal. */
export async function agentPresetSelect(
  rpc: RpcCaller,
  agentId: string,
  agentPreset: string,
  signal?: AbortSignal,
): Promise<string> {
  const value = await callApi<{ agentPreset: string }>(
    rpc,
    'agentPresets/select',
    { agentId, agentPreset },
    signal,
  )
  return value.agentPreset
}

/** Persist one preset as the user default for sessions created later.
 *
 * The write merges into the stored user section and carries the
 * deployment `default` back (the wholesale-override composition; see
 * the module comment), so the row stays valid after the write. Resolves
 * to undefined on success, or the refusal message.
 */
export async function writeDefaultPreset(
  rpc: RpcCaller,
  id: string,
): Promise<string | undefined> {
  let deploymentDefault = ''
  try {
    const described = await settingsDescribe(rpc)
    const view = described.namespaces.find((namespace) => namespace.ns === AGENT_PRESET_SETTINGS_NS)
    // The deployment default rides the boot fact (`base`) when the user
    // layer already replaced the row wholesale with a lone
    // `selected-default` (fr composes the override row wholesale, so
    // `value` then loses `default`); fall back to `base` so a
    // hand-edited document cannot permanently disable the write.
    const readDefault = (face: unknown): string => {
      if (face === null || typeof face !== 'object' || Array.isArray(face)) return ''
      const declared = (face as Record<string, unknown>)['default']
      return typeof declared === 'string' ? declared : ''
    }
    deploymentDefault = readDefault(view?.value) || readDefault(view?.base)
  } catch {
    // The describe is best-effort: without it the patch cannot carry the
    // deployment default, so the write refuses rather than stripping the
    // row's required key.
    return '无法读取当前默认值，设为默认未执行'
  }
  if (deploymentDefault === '') {
    return '当前装配未声明默认 preset，设为默认未执行'
  }
  try {
    await settingsUpdate(rpc, AGENT_PRESET_SETTINGS_NS, {
      default: deploymentDefault,
      'selected-default': id,
    })
    return undefined
  } catch (error) {
    return error instanceof Error ? error.message : String(error)
  }
}
