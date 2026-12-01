/** The permission-preset catalogue face (the composer's permission chip;
 * LEDGER H1's `Workspace Write ▾` control).
 *
 * `permissionPresets.catalog` is a process-level read (no session): the
 * selectable presets plus the default. Switching is the `/permission <preset>`
 * command line (dsh `command_permission`), so the chip's write path rides the
 * session's `commands.execute`, not a bespoke method. The catalogue values are
 * the dsh `PresetOption` shape (`value`/`name`/`description`).
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** One selectable permission preset (dsh `PresetOption`). */
export interface PermissionOption {
  readonly value: string
  readonly name: string
  readonly description?: string
}

/** The `permissionPresets.catalog` reply (the dsh wire keys). */
export interface PermissionCatalog {
  readonly options: readonly PermissionOption[]
  readonly defaultPreset: string
}

/** Read the process-level permission catalogue. */
export async function permissionCatalog(rpc: RpcCaller): Promise<PermissionCatalog> {
  const value = await callApi<{
    options?: readonly PermissionOption[]
    defaultPreset?: string
  }>(rpc, 'permissionPresets/catalog', {})
  return {
    options: Array.isArray(value.options) ? value.options : [],
    defaultPreset: typeof value.defaultPreset === 'string' ? value.defaultPreset : '',
  }
}

/** The display label of a preset value: the option name when the catalogue
 * names it, else a humanized fallback (`standard` → `Standard mode`, the dsh
 * header's label for the standard preset). */
export function permissionLabel(catalog: PermissionCatalog | undefined, value: string | undefined): string {
  if (value !== undefined) {
    const option = catalog?.options.find((row) => row.value === value)
    if (option !== undefined) return option.name
    if (value === 'standard') return 'Standard mode'
    return value
  }
  return 'Standard mode'
}
