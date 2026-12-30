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
import {
  sessionStatsOf, tokenUsageOf, type TokenUsageValue, type WindowStats,
} from '../stats/StatsPills.tsx'
import {
  contextBreakdownOf, contextPressureOf, type ContextBreakdownValue, type ContextMeterProps,
} from '../stats/ContextMeter.tsx'
import { callApi } from '../../api/rpc.ts'
import {
  displayPermissionPreset,
  permissionCatalog,
  permissionLabel,
  type PermissionCatalog,
} from '../../api/permissions.ts'
import {
  modelBadgeText,
  modelRowId,
  type ModelBadge,
  type ModelCatalogValue,
  type ModelReasoningMeta,
  type ModelSelection,
} from '../../api/model-directory.ts'
import { Tag } from '../ui-primitives/index.ts'
import type { RpcCaller } from '../../transport/rpc.ts'

/** One model row's reasoning metadata (the exact-route info the catalogue
 * carries for effort-capable models). */
export type { ModelReasoningMeta }

/** The effort caption (the dsh ModelSelect effortLabel): the selected
 * effort's catalogue name, else the provider default's name, else the
 * literal default marker for an effort-capable model parked on its default.
 * Without catalogue reasoning metadata the raw selected effort id shows (the
 * dsh `retainedEffort` arm — the pick is real, the catalogue just cannot
 * name it); `undefined` only when there is nothing to show at all. */
export function modelEffortLabel(
  reasoning: ModelReasoningMeta | undefined,
  selected: string | undefined,
): string | undefined {
  if (reasoning === undefined || reasoning.efforts === undefined) {
    return typeof selected === 'string' ? selected : undefined
  }
  const effective = selected ?? reasoning.defaultEffort
  if (effective === undefined) return 'Default'
  return reasoning.efforts.find((level) => level.id === effective)?.name ?? effective
}

/** The model selection's display label: the catalogue's model name (else the
 * raw model id) plus the reasoning-effort suffix (the dsh trigger's
 * `model · effort` caption). */
function modelLabel(catalog: ModelCatalogValue | undefined, selection: ModelSelection | null): string | undefined {
  if (selection === null) return undefined
  const group = catalog?.groups.find((row) => row.id === selection.provider)
  const model = group?.models.find((row) => row.id === selection.model)
  const base = model?.name ?? selection.model
  const effort = modelEffortLabel(model?.reasoning, selection.reasoningEffort)
  return effort === undefined ? base : `${base} · ${effort}`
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

/** Read `models/catalog` (default + groups) once per session. A refusal
 * leaves `undefined`; the chip then shows the projection's model id. */
function useModelCatalog(rpc: RpcCaller, sessionId: string | undefined): ModelCatalogValue | undefined {
  const [catalog, setCatalog] = useState<ModelCatalogValue | undefined>(undefined)
  useEffect(() => {
    if (sessionId === undefined) {
      setCatalog(undefined)
      return
    }
    let cancelled = false
    void callApi<ModelCatalogValue>(rpc, 'models/catalog', {}).then(
      (value) => { if (!cancelled) setCatalog(value) },
      () => { if (!cancelled) setCatalog(undefined) },
    )
    return () => { cancelled = true }
  }, [rpc, sessionId])
  return catalog
}

/** One model picker row (the catalogue model plus its reasoning metadata). */
export interface ModelOption {
  readonly provider: string
  readonly model: string
  readonly name: string
  readonly reasoning?: ModelReasoningMeta
  /** Provider-authored selector label from the catalog listing. */
  readonly badge?: ModelBadge
}

/** The composer base state the chips + status strip render. */
export interface ComposerBaseState {
  readonly permissionLabelText: string
  /** The projected current permission value (the menu's check). */
  readonly permissionValue: string | undefined
  readonly modelLabelText: string | undefined
  /** The current model selection's picker-row id (`provider/model`); absent
   * marks the unset state the chip's fallback label parks on. */
  readonly modelSelectedId: string | undefined
  /** The current selection's reasoning effort id, when one is set. */
  readonly modelEffort: string | undefined
  readonly permissionOptions: readonly { readonly value: string, readonly name: string }[]
  readonly modelOptions: readonly ModelOption[]
  /** The `sessionStats` projection value (the stats pills' durable totals). */
  readonly sessionStats: WindowStats | undefined
  /** The `tokenUsage` projection view crop (the usage pill). */
  readonly tokenUsage: TokenUsageValue | undefined
  /** The `contextPressure` projection value (the context meter ring). */
  readonly contextPressure: ContextMeterProps['pressure']
  /** The `contextBreakdown` projection value (the context meter breakdown). */
  readonly contextBreakdown: ContextBreakdownValue | undefined
}

/** Build the composer base state from the live projections/catalogues. */
export function useComposerBase(params: {
  readonly rpc: RpcCaller
  readonly sessionId: string | undefined
}): ComposerBaseState {
  // The `permissions` projection value is the wire view object
  // (`{currentValue}`); a bare string is tolerated for robustness but the
  // wire shape is what the host folds (WEB-11: reading it as a string was
  // the label falling to the preset-name fallback).
  const permissionsValue = useProjection(params.sessionId, 'permissions')
  const permissions = typeof permissionsValue === 'string'
    ? permissionsValue
    : typeof permissionsValue === 'object' && permissionsValue !== null
      && typeof (permissionsValue as { currentValue?: unknown }).currentValue === 'string'
      ? (permissionsValue as { currentValue: string }).currentValue
      : undefined
  const modelView = useProjection(params.sessionId, 'modelSelection')
  const projected = (typeof modelView === 'object' && modelView !== null && 'next' in modelView)
    ? (modelView as { next: ModelSelection | null }).next
    : null
  const usageValue = useProjection(params.sessionId, 'tokenUsage')
  const statsValue = useProjection(params.sessionId, 'sessionStats')
  const pressureValue = useProjection(params.sessionId, 'contextPressure')
  const breakdownValue = useProjection(params.sessionId, 'contextBreakdown')

  // The permission catalogue is a process-level read (no session needed);
  // the chips mount with a session, so the read starts with one.
  const permCatalog = usePermissionCatalog(params.rpc, params.sessionId !== undefined)
  const modelCatalog = useModelCatalog(params.rpc, params.sessionId)

  const permissionOptions = useMemo(
    () => (permCatalog?.options ?? []).map((row) => ({ value: row.value, name: row.name })),
    [permCatalog],
  )
  const modelOptions = useMemo<readonly ModelOption[]>(() => {
    const rows: ModelOption[] = []
    for (const group of modelCatalog?.groups ?? []) {
      for (const model of group.models) {
        rows.push({
          provider: group.id,
          model: model.id,
          name: model.name,
          ...(model.reasoning === undefined ? {} : { reasoning: model.reasoning }),
          ...(model.badge === undefined ? {} : { badge: model.badge }),
        })
      }
    }
    return rows
  }, [modelCatalog])

  // The chip's current model: the user's pick (or the last sent route), else
  // the catalogue default — `null` parks the chip on its fallback label
  // (the dsh directory's `intended = projected?.next ?? catalog.default`).
  const selection = projected ?? modelCatalog?.default ?? null

  return {
    permissionLabelText: permissionLabel(permCatalog, permissions),
    permissionValue: permissions,
    modelLabelText: modelLabel(modelCatalog, selection),
    modelSelectedId: selection === null ? undefined : modelRowId(selection.provider, selection.model),
    modelEffort: selection?.reasoningEffort,
    permissionOptions,
    modelOptions,
    sessionStats: sessionStatsOf(statsValue),
    tokenUsage: tokenUsageOf(usageValue),
    contextPressure: contextPressureOf(pressureValue),
    contextBreakdown: contextBreakdownOf(breakdownValue),
  }
}

/** One permission menu row's display data (the localized label + selection). */
export interface PermissionMenuRow {
  readonly value: string
  readonly label: string
  readonly selected: boolean
}

/** The permission menu's rows (the dsh PermissionSelect `items`): every
 * catalogue option under its product label, the projected current value
 * marked. */
export function permissionMenuRows(
  options: readonly { readonly value: string, readonly name: string }[],
  selectedValue: string | undefined,
): readonly PermissionMenuRow[] {
  return options.map((option) => ({
    value: option.value,
    label: displayPermissionPreset(option.value, option.name),
    selected: option.value === selectedValue,
  }))
}

/** The permission chip trigger's accessible name (the dsh
 * `t('mode', { name })` = 访问模式，当前：{name}). */
export function permissionChipAria(labelText: string, options: readonly { readonly value: string, readonly name: string }[], selectedValue: string | undefined): string {
  const current = selectedValue !== undefined
    ? options.find((option) => option.value === selectedValue)
    : undefined
  const currentLabel = current !== undefined
    ? displayPermissionPreset(current.value, current.name)
    : labelText
  return `访问模式，当前：${currentLabel}`
}

/** The permission chip + its menu (the dsh `PermissionSelect` face): the
 * trigger announces the current mode (访问模式，当前：{name}), the menu rows
 * carry the product labels and the check marks the current value. */
export function PermissionChip(props: {
  readonly labelText: string
  readonly options: readonly { readonly value: string, readonly name: string }[]
  /** The projected current value (the menu's check). */
  readonly selectedValue?: string
  readonly onPick: (value: string) => void
}): JSX.Element {
  const [open, setOpen] = useState(false)
  const rows = permissionMenuRows(props.options, props.selectedValue)
  return (
    <span className="cbChipWrap">
      <button
        type="button"
        className="cbChip"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={permissionChipAria(props.labelText, props.options, props.selectedValue)}
        title={props.labelText}
        onClick={() => { setOpen((value) => !value) }}
      >
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M8 1.8 13 4.3v3.4c0 3-2.1 5.3-5 6.5-2.9-1.2-5-3.5-5-6.5V4.3L8 1.8Z" strokeLinejoin="round" /></svg>
        <span className="cbChipLabel">{props.labelText}</span>
        <svg className="cbChipChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
      </button>
      {open && props.options.length > 0
        ? (
            <div className="cbMenu" role="menu" aria-label="访问模式">
              {rows.map((row) => (
                <button
                  key={row.value}
                  type="button"
                  role="menuitem"
                  aria-checked={row.selected}
                  className={row.selected ? 'cbMenuItem cbMenuItemSelected' : 'cbMenuItem'}
                  onClick={() => { setOpen(false); props.onPick(row.value) }}
                >
                  <span className="cbMenuItemLabel">{row.label}</span>
                  {row.selected
                    ? (
                        <svg className="cbMenuItemCheck" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true"><path d="m3.5 8.5 3 3 6-7" strokeLinecap="round" strokeLinejoin="round" /></svg>
                      )
                    : null}
                </button>
              ))}
            </div>
          )
        : null}
    </span>
  )
}

/** The model chip trigger's label pair (the dsh ModelSelect trigger): the
 * fallback 请选择模型 parks an unset seat (WEB-12: a blank session gets its
 * picker before the first message), and the aria name announces the current
 * model and reasoning effort when one is set. */
export function modelChipTriggerAria(
  options: readonly ModelOption[],
  selectedId: string | undefined,
  selectedEffort?: string,
): string {
  const current = options.find(
    (option) => modelRowId(option.provider, option.model) === selectedId,
  )
  if (current === undefined) return '请选择模型'
  const effort = modelEffortLabel(current.reasoning, selectedEffort)
  return effort === undefined
    ? `选择模型，当前 ${current.name}`
    : `选择模型，当前 ${current.name}，推理等级 ${effort}`
}

/** One model menu row's display data (the label + selection). */
export interface ModelMenuRow {
  readonly id: string
  readonly label: string
  readonly selected: boolean
  readonly badge?: string
}

/** The model menu's rows: the catalogue rows, the current selection's row
 * id marked. */
export function modelMenuRows(
  options: readonly ModelOption[],
  selectedId: string | undefined,
): readonly ModelMenuRow[] {
  return options.map((option) => {
    const id = modelRowId(option.provider, option.model)
    return {
      id,
      label: option.name,
      selected: id === selectedId,
      ...(option.badge === undefined ? {} : { badge: modelBadgeText(option.badge) }),
    }
  })
}

/** The model chip + its menu (the dsh ModelSelect trigger face): the root
 * pane offers the Model and Effort rows, each drilling into its own list
 * (the dsh two-level menu). An unset selection parks the trigger on the
 * 请选择模型 fallback instead of hiding the seat; the menu opens on every
 * press and renders an honest empty row over an empty catalog. */
export function ModelChip(props: {
  readonly labelText: string
  readonly options: readonly ModelOption[]
  /** The current selection's row id (the menu's check); absent = unset. */
  readonly selectedId?: string
  /** The current selection's reasoning effort id, when one is set. */
  readonly selectedEffort?: string
  readonly onPick: (provider: string, model: string, effort?: string) => void
}): JSX.Element {
  const [open, setOpen] = useState(false)
  const [pane, setPane] = useState<'root' | 'model' | 'effort'>('root')
  const current = props.options.find(
    (option) => modelRowId(option.provider, option.model) === props.selectedId,
  )
  const reasoning = current?.reasoning
  const effortLabel = modelEffortLabel(reasoning, props.selectedEffort)
  const effortChoices = useMemo(() => {
    if (reasoning === undefined) return []
    const choices: { readonly key: string, readonly effort: string | undefined, readonly label: string }[] = []
    if (reasoning.defaultEffort === undefined) {
      choices.push({ key: 'provider-default', effort: undefined, label: 'Default' })
    }
    for (const level of reasoning.efforts ?? []) {
      choices.push({ key: `effort:${level.id}`, effort: level.id, label: level.name })
    }
    return choices
  }, [reasoning])
  const groups = useMemo(() => {
    const map = new Map<string, ModelOption[]>()
    for (const option of props.options) {
      const list = map.get(option.provider) ?? []
      list.push(option)
      map.set(option.provider, list)
    }
    return [...map.entries()]
  }, [props.options])
  const close = (): void => {
    setOpen(false)
    setPane('root')
  }
  const chooseModel = (option: ModelOption): void => {
    const sameRoute = current?.provider === option.provider && current.model === option.model
    const nextEffort = sameRoute
      ? (props.selectedEffort ?? option.reasoning?.defaultEffort)
      : option.reasoning?.defaultEffort
    close()
    props.onPick(option.provider, option.model, nextEffort)
  }
  const chooseEffort = (effort: string | undefined): void => {
    if (current === undefined) return
    close()
    props.onPick(current.provider, current.model, effort)
  }
  return (
    <span className="cbChipWrap">
      <button
        type="button"
        className="cbChip cbChipModel"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={modelChipTriggerAria(props.options, props.selectedId, props.selectedEffort)}
        title={props.labelText}
        onClick={() => {
          setOpen((value) => !value)
          setPane('root')
        }}
      >
        {current?.badge !== undefined
          ? <Tag tone={current.badge.tone} className="cbChipBadge">{modelBadgeText(current.badge)}</Tag>
          : null}
        <span className="cbChipLabel">{props.labelText}</span>
        <svg className="cbChipChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
      </button>
      {open
        ? (
            <div className="cbMenu cbMenuEnd" role="menu" aria-label="模型与推理等级">
              {pane === 'root' && (
                <>
                  <button
                    type="button"
                    role="menuitem"
                    className="cbMenuItem"
                    onClick={() => { setPane('model') }}
                  >
                    <span className="cbMenuItemLabel">模型</span>
                    <span className="cbMenuValue">{current?.name ?? props.labelText}</span>
                    <svg className="cbMenuChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m4.5 3 3 3-3 3" strokeLinecap="round" strokeLinejoin="round" /></svg>
                  </button>
                  {reasoning !== undefined && (
                    <button
                      type="button"
                      role="menuitem"
                      className="cbMenuItem"
                      onClick={() => { setPane('effort') }}
                    >
                      <span className="cbMenuItemLabel">推理等级</span>
                      <span className="cbMenuValue">{effortLabel ?? 'Default'}</span>
                      <svg className="cbMenuChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m4.5 3 3 3-3 3" strokeLinecap="round" strokeLinejoin="round" /></svg>
                    </button>
                  )}
                </>
              )}
              {pane === 'model' && (
                <>
                  <button
                    type="button"
                    role="menuitem"
                    className="cbMenuItem cbMenuBack"
                    onClick={() => { setPane('root') }}
                  >
                    <span className="cbMenuItemLabel">‹ 返回</span>
                  </button>
                  {groups.map(([provider, options]) => (
                    <div key={provider}>
                      <div className="cbMenuGroupTitle" role="presentation">{provider}</div>
                      {options.map((option) => {
                        const id = modelRowId(option.provider, option.model)
                        const selected = id === props.selectedId
                        return (
                          <button
                            key={id}
                            type="button"
                            role="menuitemradio"
                            aria-checked={selected}
                            className={selected ? 'cbMenuItem cbMenuItemSelected' : 'cbMenuItem'}
                            onClick={() => { chooseModel(option) }}
                          >
                            <span className="cbMenuItemLabel">{option.name}</span>
                            {option.badge !== undefined
                              ? <Tag tone={option.badge.tone} className="cbMenuItemBadge">{modelBadgeText(option.badge)}</Tag>
                              : null}
                            {selected
                              ? (
                                  <svg className="cbMenuItemCheck" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true"><path d="m3.5 8.5 3 3 6-7" strokeLinecap="round" strokeLinejoin="round" /></svg>
                                )
                              : null}
                          </button>
                        )
                      })}
                    </div>
                  ))}
                  {props.options.length === 0 && (
                    <div className="cbMenuEmpty" role="status">暂无可用模型</div>
                  )}
                </>
              )}
              {pane === 'effort' && (
                <>
                  <button
                    type="button"
                    role="menuitem"
                    className="cbMenuItem cbMenuBack"
                    onClick={() => { setPane('root') }}
                  >
                    <span className="cbMenuItemLabel">‹ 返回</span>
                  </button>
                  {effortChoices.length === 0
                    ? <div className="cbMenuEmpty" role="status">当前模型未提供推理等级。</div>
                    : effortChoices.map((choice) => {
                        const selected = (props.selectedEffort ?? reasoning?.defaultEffort) === choice.effort
                        return (
                          <button
                            key={choice.key}
                            type="button"
                            role="menuitemradio"
                            aria-checked={selected}
                            className={selected ? 'cbMenuItem cbMenuItemSelected' : 'cbMenuItem'}
                            onClick={() => { chooseEffort(choice.effort) }}
                          >
                            <span className="cbMenuItemLabel">{choice.label}</span>
                            {selected
                              ? (
                                  <svg className="cbMenuItemCheck" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true"><path d="m3.5 8.5 3 3 6-7" strokeLinecap="round" strokeLinejoin="round" /></svg>
                                )
                              : null}
                          </button>
                        )
                      })}
                </>
              )}
            </div>
          )
        : null}
    </span>
  )
}

/** The chip handler bindings the composer wires. The write faces ride the
 * existing command/model calls; a settled write refreshes the session's
 * projections — fr's projection cells advance on the read path (the
 * decision-51 fold discipline), so the chip's value source needs the
 * explicit checkpoint read to see the write it just made. */
export function useComposerBaseActions(params: {
  readonly executeCommandLine: (line: string) => Promise<void> | void
  readonly selectModel: (provider: string, model: string, effort?: string) => Promise<void> | void
  readonly refreshAfterWrite?: () => void
}): {
  readonly onPickPermission: (value: string) => void
  readonly onPickModel: (provider: string, model: string, effort?: string) => void
} {
  const { executeCommandLine, selectModel, refreshAfterWrite } = params
  const onPickPermission = useCallback((value: string) => {
    void Promise.resolve(executeCommandLine(`/permission ${value}`)).then(() => {
      refreshAfterWrite?.()
    })
  }, [executeCommandLine, refreshAfterWrite])
  const onPickModel = useCallback((provider: string, model: string, effort?: string) => {
    void Promise.resolve(selectModel(provider, model, effort)).then(() => {
      refreshAfterWrite?.()
    })
  }, [selectModel, refreshAfterWrite])
  return { onPickPermission, onPickModel }
}
