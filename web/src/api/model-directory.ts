/** The `/model` directory (W6-b, REQ-FR-WEB-W6B-8/9): the shared model
 * catalogue plus the current selection, over `models/catalog` (dsh 0.4 moved
 * the catalogue out of the `session` namespace) / `session.selectModel` and
 * the durable `modelSelection` projection.
 *
 * The current value comes from two real sources, in this order: the durable
 * projection's `next` (the user's pick, else the last sent route), and the
 * catalogue's `default`. There is no third fallback — an absent value stays
 * `null` and the picker parks on the first row rather than inventing a
 * selection (dsh `directory.ts` `intended = projected?.next ?? catalog.default`).
 */

import { ApiError, callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import type { SelectOption } from '../components/slash/popup.ts'

/** One model selection. */
export interface ModelSelection {
  readonly provider: string
  readonly model: string
  readonly reasoningEffort?: string
}

/** Emphasis of a model badge (dsh `LlmModelBadgeTone`). */
export type ModelBadgeTone = 'neutral' | 'info' | 'success' | 'warning'

/** One provider-authored selector label (dsh `LlmModelBadge`). */
export interface ModelBadge {
  readonly text: string | Readonly<Record<string, string>>
  readonly tone: ModelBadgeTone
}

/** One localized label (the dsh `LocalizedText` union). */
export type LocalizedText = string | Readonly<Record<string, string>>

/** Resolve one localized label: the active locale, then English, then the
 * first translation (dsh `resolveText`). */
export function resolveLocalizedText(label: LocalizedText, locale = 'zh'): string {
  if (typeof label === 'string') return label
  return label[locale] ?? label.en ?? Object.values(label)[0] ?? ''
}

/** One auxiliary task declaration in the catalog (dsh
 * `AuxiliarySlotDescriptor`). */
export interface AuxiliarySlotDescriptor {
  readonly rowId?: string
  readonly settingsNs: string
  readonly notice?: 'history' | 'fullAccess' | 'sessionLog'
  readonly id: string
  readonly label: LocalizedText
  readonly defaultModel: 'primary' | 'auxiliary'
  readonly defaultEffort: 'lowest' | 'inherit'
}

/** One model inside its provider group (dsh `ModelCatalogModel`). */
export interface ModelCatalogModel {
  readonly id: string
  readonly name: string
  readonly description?: string
  /** The exact-route reasoning metadata (effort-capable models only; the
   * dsh catalog model's `reasoning`). */
  readonly reasoning?: ModelReasoningMeta
  /** Provider-authored label shown beside the model name (dsh 0.4 listing badge). */
  readonly badge?: ModelBadge
}

/** One provider's successfully loaded models (the catalogue group). */
export interface ModelProviderGroup {
  readonly id: string
  readonly name: string
  readonly models: readonly ModelCatalogModel[]
}

/** The badge's text for one locale (dsh `resolveText`: active locale, else English). */
export function modelBadgeText(badge: ModelBadge, locale = 'zh'): string {
  if (typeof badge.text === 'string') return badge.text
  return badge.text[locale] ?? badge.text.en ?? Object.values(badge.text)[0] ?? ''
}

/** One model's reasoning-effort metadata (the dsh catalog `reasoning`). */
export interface ModelReasoningMeta {
  readonly defaultEffort?: string
  readonly efforts?: readonly { readonly id: string, readonly name: string }[]
}

/** One provider whose catalogue lookup failed. */
export interface ModelCatalogFailure {
  readonly id: string
  readonly name: string
  readonly message: string
}

/** The `models/catalog` reply (dsh `ModelCatalog`). */
export interface ModelCatalogValue {
  readonly default: ModelSelection | null
  /** Active auxiliary tasks in declaration order (absent without the service). */
  readonly auxiliarySlots?: readonly AuxiliarySlotDescriptor[]
  /** Automatic selection for these listings, `'primary'` for fallback, or null
   * when discovery failed. */
  readonly auxiliaryAutomatic?: ModelSelection | 'primary' | null
  readonly routableProviders: readonly string[]
  readonly groups: readonly ModelProviderGroup[]
  readonly failures: readonly ModelCatalogFailure[]
}

/** Read the model catalog over `models/catalog` (dsh `ModelController.catalog`). */
export function readModelCatalog(rpc: RpcCaller, signal?: AbortSignal): Promise<ModelCatalogValue> {
  return callApi<ModelCatalogValue>(rpc, 'models/catalog', {}, signal)
}

/** The durable `modelSelection` projection's client view (dsh view schema). */
export interface ModelSelectionView {
  readonly lastUsed: ModelSelection | null
  readonly next: ModelSelection | null
}

/** The model directory's state. */
export interface ModelDirectoryState {
  /** The effective selection (`projected.next ?? catalog.default`), or null. */
  readonly current: ModelSelection | null
  readonly groups: readonly ModelProviderGroup[]
  readonly failures: readonly ModelCatalogFailure[]
  readonly status: 'idle' | 'loading' | 'ready' | 'error'
  readonly error: string | null
}

/** The closed rest state. */
export const MODEL_DIRECTORY_IDLE: ModelDirectoryState = {
  current: null,
  groups: [],
  failures: [],
  status: 'idle',
  error: null,
}

/** One row's opaque id (`provider/model`; resolved by lookup, never parsed). */
export function modelRowId(provider: string, model: string): string {
  return `${provider}/${model}`
}

/**
 * Flatten the catalogue into picker rows (dsh `optionsOf`): a failure row is
 * listed for visibility but never selectable, so it carries no `group`.
 * @param catalog - the loaded catalogue.
 * @param current - the effective selection (marks the `active` row).
 * @param loadErrorMessage - the failure-row copy template.
 */
export function modelOptions(
  catalog: ModelCatalogValue,
  current: ModelSelection | null,
  loadErrorMessage: (message: string) => string,
): readonly SelectOption[] {
  const rows: SelectOption[] = []
  for (const group of catalog.groups) {
    for (const model of group.models) {
      const sameRoute = current !== null && current.provider === group.id && current.model === model.id
      rows.push({
        id: modelRowId(group.id, model.id),
        label: model.name,
        group: { name: group.id, label: group.name },
        ...(model.badge === undefined ? {} : { badge: modelBadgeText(model.badge) }),
        ...(sameRoute ? { active: true } : {}),
      })
    }
  }
  for (const failure of catalog.failures) {
    rows.push({
      id: `failure/${failure.id}`,
      label: failure.name,
      detail: loadErrorMessage(failure.message),
    })
  }
  return rows
}

/**
 * Resolve a picker row back to its selection by matching the loaded groups
 * (ids stay opaque; dsh `selectionOf`).
 * @returns the selection, or undefined for a failure row / stale id.
 */
export function selectionOfRow(
  catalog: ModelCatalogValue,
  id: string,
  current?: ModelSelection | null,
): ModelSelection | undefined {
  for (const group of catalog.groups) {
    for (const model of group.models) {
      if (modelRowId(group.id, model.id) !== id) continue
      const sameRoute = current !== null && current !== undefined
        && current.provider === group.id && current.model === model.id
      const reasoningEffort = sameRoute
        ? (current.reasoningEffort ?? model.reasoning?.defaultEffort)
        : model.reasoning?.defaultEffort
      return {
        provider: group.id,
        model: model.id,
        ...(reasoningEffort === undefined ? {} : { reasoningEffort }),
      }
    }
  }
  return undefined
}

/**
 * The effective current selection (dsh
 * `intended = projected?.next ?? catalog.value?.default`).
 * @param projected - the durable projection's view, or undefined when the
 * capability is absent.
 * @param catalog - the loaded catalogue, or undefined before any load.
 * @returns the selection, or null — never a fabricated one.
 */
export function currentSelection(
  projected: ModelSelectionView | undefined,
  catalog: ModelCatalogValue | undefined,
): ModelSelection | null {
  if (projected?.next !== undefined && projected.next !== null) return projected.next
  if (catalog !== undefined && catalog.default !== null) return catalog.default
  return null
}

/** The `/model` directory controller. */
export class ModelDirectory {
  private state: ModelDirectoryState = MODEL_DIRECTORY_IDLE
  private catalog: ModelCatalogValue | undefined
  private projected: ModelSelectionView | undefined
  private disposed = false
  private generation = 0

  /**
   * @param rpc - the `/api` caller.
   * @param sessionId - the session whose selection this directory carries.
   * @param publish - called with each new state snapshot.
   */
  constructor(
    private readonly rpc: RpcCaller,
    private readonly sessionId: string,
    private readonly publish: (state: ModelDirectoryState) => void,
  ) {}

  /** The current snapshot. */
  snapshot(): ModelDirectoryState {
    return this.state
  }

  /** The session this directory carries (the popup's rebind check). */
  sessionIdOf(): string {
    return this.sessionId
  }

  /** Load the catalogue and recompute the effective selection. */
  async load(signal?: AbortSignal): Promise<ModelDirectoryState> {
    const generation = ++this.generation
    this.state = { ...this.state, status: 'loading', error: null }
    this.publish(this.state)
    try {
      const catalog = await callApi<ModelCatalogValue>(this.rpc, 'models/catalog', {}, signal)
      if (this.disposed || generation !== this.generation) return this.state
      this.catalog = catalog
      this.state = {
        current: currentSelection(this.projected, catalog),
        groups: catalog.groups ?? [],
        failures: catalog.failures ?? [],
        status: 'ready',
        error: null,
      }
      this.publish(this.state)
      return this.state
    } catch (error) {
      if (this.disposed || generation !== this.generation) return this.state
      this.state = {
        ...this.state,
        status: 'error',
        error: messageOf(error),
      }
      this.publish(this.state)
      return this.state
    }
  }

  /**
   * Record the durable projection's view (a `modelSelection` frame or a
   * baseline read) and recompute the effective selection.
   */
  applyProjection(view: unknown): void {
    const projected = asProjection(view)
    if (projected === undefined && view !== undefined) return
    this.projected = projected
    this.state = { ...this.state, current: currentSelection(this.projected, this.catalog) }
    this.publish(this.state)
  }

  /**
   * The picker's option rows (one load, reused by every open). A failure row
   * carries no group, which is what makes it unselectable.
   */
  pickerOptions(): readonly SelectOption[] {
    if (this.catalog === undefined) return []
    return modelOptions(this.catalog, this.state.current, message => `目录加载失败：${message}`)
  }

  /**
   * Resolve one picker row back to its selection (dsh `selectionOf`).
   * @returns the selection, or undefined for a failure row / stale id.
   */
  resolveRow(id: string): ModelSelection | undefined {
    return this.catalog === undefined
      ? undefined
      : selectionOfRow(this.catalog, id, this.state.current)
  }

  /**
   * Submit one pick through `session.selectModel` (dsh `directory.select`).
   * @throws ApiError carrying the host's refusal code and message.
   */
  async select(selection: ModelSelection, signal?: AbortSignal): Promise<void> {
    const generation = ++this.generation
    try {
      await callApi(this.rpc, 'session/selectModel', {
        sessionId: this.sessionId,
        provider: selection.provider,
        model: selection.model,
        ...(selection.reasoningEffort === undefined ? {} : { reasoningEffort: selection.reasoningEffort }),
      }, signal)
      if (this.disposed || generation !== this.generation) return
      // The durable projection reaches us on the control stream; until then
      // the pick is what this session uses, which is the host's answer.
      this.state = { ...this.state, current: selection }
      this.publish(this.state)
    } catch (error) {
      if (this.disposed || generation !== this.generation) throw error
      this.state = { ...this.state, status: 'error', error: messageOf(error) }
      this.publish(this.state)
      throw error
    }
  }

  /** Scope teardown: stop publishing. */
  dispose(): void {
    this.disposed = true
    this.generation += 1
  }
}

/** Read one projection value as the `modelSelection` view, or undefined. */
function asProjection(value: unknown): ModelSelectionView | undefined {
  if (value === undefined || value === null || typeof value !== 'object') return undefined
  const record = value as Record<string, unknown>
  return {
    lastUsed: asSelection(record.lastUsed),
    next: asSelection(record.next),
  }
}

function asSelection(value: unknown): ModelSelection | null {
  if (value === null || value === undefined || typeof value !== 'object') return null
  const record = value as Record<string, unknown>
  if (typeof record.provider !== 'string' || typeof record.model !== 'string') return null
  return {
    provider: record.provider,
    model: record.model,
    ...(typeof record.reasoningEffort === 'string' ? { reasoningEffort: record.reasoningEffort } : {}),
  }
}

function messageOf(error: unknown): string {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`
  return error instanceof Error ? error.message : String(error)
}

/** Submit one model selection for a session (the `session.selectModel` call the
 * composer's model chip uses; the durable `modelSelection` projection reaches
 * the client on the control stream). */
export async function selectSessionModel(
  rpc: RpcCaller,
  sessionId: string,
  selection: { readonly provider: string, readonly model: string, readonly reasoningEffort?: string },
): Promise<void> {
  await callApi(rpc, 'session/selectModel', {
    sessionId,
    provider: selection.provider,
    model: selection.model,
    ...(selection.reasoningEffort === undefined ? {} : { reasoningEffort: selection.reasoningEffort }),
  })
}
