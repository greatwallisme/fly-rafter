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

/** The display label of a preset value. Built-in presets render their product
 * label (the dsh `displayPermissionPreset`: a host name equal to the machine
 * value or the shipped English label is a placeholder, so the localized label
 * wins); a genuinely host-configured name passes through; an unknown value
 * gets the conventional title case (the dsh `displayPresetName`). */
export function permissionLabel(catalog: PermissionCatalog | undefined, value: string | undefined): string {
  // No projected value yet composes the catalogue's default (the host's own
  // answer for a fresh session) — never an invented preset name.
  const resolved = value ?? catalog?.defaultPreset
  if (resolved === undefined || resolved === '') return ''
  const option = catalog?.options.find((row) => row.value === resolved)
  return displayPermissionPreset(resolved, option?.name)
}

/** Locale dictionary key for a built-in permission preset label. */
type PermissionPresetLabelKey = 'preset.readOnly' | 'preset.workspaceWrite' | 'preset.fullAccess'

/** The shipped English labels (the dsh `DEFAULT_PRESET_LABELS`): a host name
 * equal to one of these is the placeholder the built-in label replaces. */
const PRESET_LABEL_KEYS = new Map<string, PermissionPresetLabelKey>([
  ['read-only', 'preset.readOnly'],
  ['workspace-write', 'preset.workspaceWrite'],
  ['danger-full-access', 'preset.fullAccess'],
])

const DEFAULT_PRESET_LABELS: Record<PermissionPresetLabelKey, string> = {
  'preset.readOnly': 'Read Only',
  'preset.workspaceWrite': 'Workspace Write',
  'preset.fullAccess': 'Full access',
}

/** The built-in product labels (the dsh `PERMISSION_ACCESS_NS` zh dictionary). */
const PRESET_LABELS: Record<PermissionPresetLabelKey, string> = {
  'preset.readOnly': '仅可查看',
  'preset.workspaceWrite': '工作区内修改',
  'preset.fullAccess': '完全权限',
}

/** Convert conventional kebab-case names into user-facing title case (the dsh
 * `displayPresetName`); a non-kebab label passes through unchanged. */
export function displayPresetName(name: string): string {
  if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(name)) return name
  return name.split('-').map((word) => word.charAt(0).toUpperCase() + word.slice(1)).join(' ')
}

/** Render a permission preset under its product label (the dsh
 * `displayPermissionPreset`): the built-in label wins while the host name is
 * still the machine value or the shipped English placeholder; a host name the
 * deployment actually configured passes through. */
export function displayPermissionPreset(value: string, name: string | undefined): string {
  const key = PRESET_LABEL_KEYS.get(value)
  if (key !== undefined && (name === undefined || name === value || name === DEFAULT_PRESET_LABELS[key])) {
    return PRESET_LABELS[key]
  }
  return displayPresetName(name ?? value)
}
