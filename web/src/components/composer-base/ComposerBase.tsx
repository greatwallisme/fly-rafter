/** The composer's base controls (LEDGER H1/H7: the `Workspace Write ▾` and
 * `DeepSeek-… High ▾` controls plus the status strip; dsh
 * `dom/24-turn-settled.body.html` shows them in the input card's toolbar and a
 * stats row beneath the card).
 *
 * The permission chip reads the real `permissionPresets/catalog` + the session
 * `permissions` projection and switches via the `/permission <preset>` command
 * line. The model chip reads the session `modelCatalog` + `modelSelection`
 * projection and switches via `session.selectModel`. The status strip shows the
 * `tokenUsage` projection's counts honestly (a token count the host has not
 * published renders nothing, never a fabricated zero). Everything here reads
 * finished projections — no value is fabricated.
 */

import { useCallback, useEffect, useMemo, useState, type JSX } from 'react'
import { useProjection } from '../../state/hooks.ts'
import { callApi } from '../../api/rpc.ts'
import {
  permissionCatalog,
  permissionLabel,
  type PermissionCatalog,
} from '../../api/permissions.ts'
import {
  modelRowId,
  type ModelCatalogValue,
  type ModelSelection,
} from '../../api/model-directory.ts'
import type { RpcCaller } from '../../transport/rpc.ts'

/** The model selection's display label: prefer the catalogue's model name,
 * else the raw model id. */
function modelLabel(catalog: ModelCatalogValue | undefined, selection: ModelSelection | null): string | undefined {
  if (selection === null) return undefined
  const group = catalog?.groups.find((row) => row.id === selection.provider)
  const model = group?.models.find((row) => row.id === selection.model)
  return model?.name ?? selection.model
}

/** Subscribe to `permissionPresets/catalog` (one read, no session needed). */
function usePermissionCatalog(rpc: RpcCaller, enabled: boolean): PermissionCatalog | undefined {
  const [catalog, setCatalog] = useState<PermissionCatalog | undefined>(undefined)
  useEffect(() => {
    if (!enabled) return
    let cancelled = false
    void permissionCatalog(rpc).then(
      (value) => { if (!cancelled) setCatalog(value) },
      () => { /* a refused catalog leaves the chip on its fallback label */ },
    )
    return () => { cancelled = true }
  }, [rpc, enabled])
  return catalog
}

/** Read the session `modelCatalog` (default + groups) once per session. A
 * refusal leaves `undefined`; the chip then shows the projection's model id. */
function useModelCatalog(rpc: RpcCaller, sessionId: string | undefined): ModelCatalogValue | undefined {
  const [catalog, setCatalog] = useState<ModelCatalogValue | undefined>(undefined)
  useEffect(() => {
    if (sessionId === undefined) {
      setCatalog(undefined)
      return
    }
    let cancelled = false
    void callApi<ModelCatalogValue>(rpc, 'session/modelCatalog', {}).then(
      (value) => { if (!cancelled) setCatalog(value) },
      () => { if (!cancelled) setCatalog(undefined) },
    )
    return () => { cancelled = true }
  }, [rpc, sessionId])
  return catalog
}

/** The composer base state the chips + status strip render. */
export interface ComposerBaseState {
  readonly permissionLabelText: string
  readonly modelLabelText: string | undefined
  readonly permissionOptions: readonly { readonly value: string, readonly name: string }[]
  readonly modelOptions: readonly { readonly provider: string, readonly model: string, readonly name: string }[]
  readonly status: readonly { readonly label: string, readonly value: string }[]
}

/** Build the composer base state from the live projections/catalogues. */
export function useComposerBase(params: {
  readonly rpc: RpcCaller
  readonly sessionId: string | undefined
}): ComposerBaseState {
  const permissionsValue = useProjection(params.sessionId, 'permissions')
  const permissions = typeof permissionsValue === 'string' ? permissionsValue : undefined
  const modelView = useProjection(params.sessionId, 'modelSelection')
  const selection = (typeof modelView === 'object' && modelView !== null && 'next' in modelView)
    ? (modelView as { next: ModelSelection | null }).next
    : null
  const usageValue = useProjection(params.sessionId, 'tokenUsage')

  const permCatalog = usePermissionCatalog(params.rpc, params.sessionId !== undefined)
  const modelCatalog = useModelCatalog(params.rpc, params.sessionId)

  const permissionOptions = useMemo(
    () => (permCatalog?.options ?? []).map((row) => ({ value: row.value, name: row.name })),
    [permCatalog],
  )
  const modelOptions = useMemo(() => {
    const rows: { provider: string, model: string, name: string }[] = []
    for (const group of modelCatalog?.groups ?? []) {
      for (const model of group.models) rows.push({ provider: group.id, model: model.id, name: model.name })
    }
    return rows
  }, [modelCatalog])

  const status = useMemo(() => tokenStatus(usageValue), [usageValue])

  return {
    permissionLabelText: permissionLabel(permCatalog, permissions),
    modelLabelText: modelLabel(modelCatalog, selection),
    permissionOptions,
    modelOptions,
    status,
  }
}

/** Format the `tokenUsage` projection into status entries. Only counts the
 * projection actually carries are shown; an absent projection yields an empty
 * strip rather than fabricated zeros. */
function tokenStatus(value: unknown): readonly { readonly label: string, readonly value: string }[] {
  if (typeof value !== 'object' || value === null) return []
  const record = value as Record<string, unknown>
  const num = (key: string): number | undefined => {
    const raw = record[key]
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : undefined
  }
  const entries: { label: string, value: string }[] = []
  // The `tokenUsage` view (fr-token-meter) publishes `uncachedInputTokens` /
  // `outputTokens` / `cacheReadTokens` / `cacheWriteTokens` — not `inputTokens`.
  const input = num('uncachedInputTokens')
  const output = num('outputTokens')
  const cacheRead = num('cacheReadTokens')
  if (input !== undefined || output !== undefined) {
    entries.push({ label: 'Token', value: String((input ?? 0) + (output ?? 0)) })
  }
  if (cacheRead !== undefined) {
    entries.push({ label: 'Cache', value: String(cacheRead) })
  }
  return entries
}

/** The permission chip + its menu. */
export function PermissionChip(props: {
  readonly labelText: string
  readonly options: readonly { readonly value: string, readonly name: string }[]
  readonly onPick: (value: string) => void
}): JSX.Element {
  const [open, setOpen] = useState(false)
  return (
    <span className="cbChipWrap">
      <button
        type="button"
        className="cbChip"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => { setOpen((value) => !value) }}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M8 1.8 13 4.3v3.4c0 3-2.1 5.3-5 6.5-2.9-1.2-5-3.5-5-6.5V4.3L8 1.8Z" strokeLinejoin="round" /></svg>
        <span className="cbChipLabel">{props.labelText}</span>
        <svg className="cbChipChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
      </button>
      {open && props.options.length > 0
        ? (
            <div className="cbMenu" role="menu" aria-label="权限模式">
              {props.options.map((option) => (
                <button
                  key={option.value}
                  type="button"
                  role="menuitem"
                  className="cbMenuItem"
                  onClick={() => { setOpen(false); props.onPick(option.value) }}
                >
                  {option.name}
                </button>
              ))}
            </div>
          )
        : null}
    </span>
  )
}

/** The model chip + its menu. */
export function ModelChip(props: {
  readonly labelText: string
  readonly options: readonly { readonly provider: string, readonly model: string, readonly name: string }[]
  readonly onPick: (provider: string, model: string) => void
}): JSX.Element {
  const [open, setOpen] = useState(false)
  return (
    <span className="cbChipWrap">
      <button
        type="button"
        className="cbChip cbChipModel"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => { setOpen((value) => !value) }}
      >
        <span className="cbChipLabel">{props.labelText}</span>
        <svg className="cbChipChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
      </button>
      {open && props.options.length > 0
        ? (
            <div className="cbMenu cbMenuEnd" role="menu" aria-label="选择模型">
              {props.options.map((option) => (
                <button
                  key={modelRowId(option.provider, option.model)}
                  type="button"
                  role="menuitem"
                  className="cbMenuItem"
                  onClick={() => { setOpen(false); props.onPick(option.provider, option.model) }}
                >
                  {option.name}
                </button>
              ))}
            </div>
          )
        : null}
    </span>
  )
}

/** The status strip beneath the composer (dsh stats row). */
export function ComposerStatus(props: {
  readonly entries: readonly { readonly label: string, readonly value: string }[]
}): JSX.Element | null {
  if (props.entries.length === 0) return null
  return (
    <div className="cbStatus" role="status" aria-label="会话状态">
      {props.entries.map((entry) => (
        <span className="cbStatusItem" key={entry.label}>
          <span className="cbStatusLabel">{entry.label}</span>
          <span className="cbStatusValue">{entry.value}</span>
        </span>
      ))}
    </div>
  )
}

/** The chip handler bindings the composer wires. */
export function useComposerBaseActions(params: {
  readonly executeCommandLine: (line: string) => void
  readonly selectModel: (provider: string, model: string) => void
}): {
  readonly onPickPermission: (value: string) => void
  readonly onPickModel: (provider: string, model: string) => void
} {
  const { executeCommandLine, selectModel } = params
  const onPickPermission = useCallback((value: string) => {
    executeCommandLine(`/permission ${value}`)
  }, [executeCommandLine])
  const onPickModel = useCallback((provider: string, model: string) => {
    selectModel(provider, model)
  }, [selectModel])
  return { onPickPermission, onPickModel }
}
