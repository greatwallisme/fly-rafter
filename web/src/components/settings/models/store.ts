/** Models page join: live routes, declared settings addresses and redacted
 * credential facts. Every row resolves from the next describe answer. */
import { unavailableError } from '../../../api/errors.ts'
import type {
  CredentialInfo, LlmConfigurableProvider, LlmProviderInfo, SettingsNamespaceView,
} from '../../../api/settings.ts'
import { credentialsDescribe, llmListConfigurableProviders, llmListProviders } from '../../../api/settings.ts'
import { readModelCatalog, resolveLocalizedText } from '../../../api/model-directory.ts'
import type { LocalizedText, ModelCatalogValue } from '../../../api/model-directory.ts'
import type { RpcCaller } from '../../../transport/rpc.ts'
import type { SettingsDescribeMirror } from '../../../state/settings-mirror.ts'
import type { SettingsSchemaOperations, LlmNativeAuth } from '../schema-operations.ts'

const PROBE_ROUTE = '\u0000probe'

/** Shared auxiliary preference namespace used on the Models and Plugins pages. */
export const AUXILIARY_NS = 'auxiliary-model'

type CatalogResult = { readonly catalog: ModelCatalogValue } | { readonly error: string }

/** The latest confirmed auxiliary preferences and available models, or the
 * catalog failure (dsh `AuxiliarySettings`). */
export type AuxiliarySettings =
  | { readonly catalog: ModelCatalogValue; readonly namespace: SettingsNamespaceView }
  | { readonly error: string }

export interface ProviderDirectoryEntry {
  readonly provider: string
  readonly displayName: string
  readonly settingsNs: string
  readonly settingsPath: readonly string[]
  readonly active: boolean
  readonly declared?: boolean
  readonly defaultBaseURL?: string
  readonly baseURLEnv?: readonly string[]
  readonly nativeAuth?: LlmNativeAuth
  readonly error?: string
}

export function joinProviderDirectory(registered: readonly LlmProviderInfo[], directory: readonly LlmConfigurableProvider[]): ProviderDirectoryEntry[] {
  const active = new Set(registered.map(provider => provider.id))
  const declared = new Set(directory.map(entry => entry.provider))
  const rows: ProviderDirectoryEntry[] = directory.map(entry => ({
    provider: entry.provider, displayName: entry.displayName,
    settingsNs: entry.settingsNs, settingsPath: [...entry.settingsPath], active: active.has(entry.provider),
    ...entry.declared === undefined ? {} : { declared: entry.declared },
    ...entry.defaultBaseURL === undefined ? {} : { defaultBaseURL: entry.defaultBaseURL },
    ...entry.baseURLEnv === undefined ? {} : { baseURLEnv: entry.baseURLEnv },
    ...entry.error === undefined ? {} : { error: entry.error },
  }))
  for (const provider of registered) {
    if (!declared.has(provider.id)) rows.push({ provider: provider.id, displayName: provider.name, settingsNs: '', settingsPath: [], active: true })
  }
  return rows.toSorted((left, right) =>
    (left.provider === 'deepseek-account' ? 0 : left.provider === 'deepseek-official' ? 1 : 2)
      - (right.provider === 'deepseek-account' ? 0 : right.provider === 'deepseek-official' ? 1 : 2))
}

export interface ProviderRow {
  readonly accountAvailable?: boolean
  readonly entry: ProviderDirectoryEntry
  readonly configured: boolean
  readonly removable: boolean
  readonly apiKeyEnv: string | undefined
  readonly credential: CredentialInfo | undefined
  readonly derivedCredential?: CredentialInfo
  readonly credentialChecks?: Readonly<Record<string, CredentialInfo>>
}

export interface ModelsSettingsState {
  status: 'idle' | 'loading' | 'ready' | 'error'
  error: string | null
  credentialError: string | null
  writable: boolean
  rows: readonly ProviderRow[]
  namespaces: ReadonlyMap<string, SettingsNamespaceView>
  /** Auxiliary preferences and the model catalog, when the namespace exists. */
  auxiliary?: AuxiliarySettings
}

export function deriveKeyRef(provider: string): string {
  return `${provider.toUpperCase().replace(/[^A-Z0-9]+/g, '_')}_API_KEY`
}

export function protocolChoices(namespace: SettingsNamespaceView | undefined, schema: SettingsSchemaOperations): string[] {
  if (namespace === undefined) return []
  const node = schema.nodeAtPath(schema.rehydrate(namespace.schema), ['providers', PROBE_ROUTE, 'api'])
  return node?.enum?.filter((value): value is string => typeof value === 'string') ?? []
}

export function reasoningLevelChoices(namespace: SettingsNamespaceView | undefined, schema: SettingsSchemaOperations): string[] {
  if (namespace === undefined) return []
  const root = schema.rehydrate(namespace.schema)
  const node = schema.nodeAtPath(root, ['providers', PROBE_ROUTE, 'models', '0', 'reasoning-efforts'])
    ?? schema.nodeAtPath(root, ['providers', PROBE_ROUTE, 'models', '0', 'reasoningEfforts'])
  const declared = node?.enum?.filter((value): value is string => typeof value === 'string')
  if (declared !== undefined && declared.length > 0) return declared
  // fr's schema declares the reasoning-efforts union but not dict keys; both
  // provider parsers accept exactly ThinkingLevel::ALL in escalation order.
  return node === undefined ? [] : ['off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']
}

function apiKeyEnvOf(namespace: SettingsNamespaceView | undefined, path: readonly string[], schema: SettingsSchemaOperations): string | undefined {
  const profile = schema.getPath(namespace?.value, path)
  const ref = typeof profile === 'object' && profile !== null ? (profile as Record<string, unknown>)['api-key-env'] : undefined
  return typeof ref === 'string' && ref.length > 0 ? ref : undefined
}

class Snapshot<T> {
  private value: T
  private readonly listeners = new Set<() => void>()
  constructor(initial: T) { this.value = initial }
  getSnapshot = (): T => this.value
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => { this.listeners.delete(listener) }
  }
  update(update: (state: T) => void): void {
    this.value = { ...this.value }
    update(this.value)
    for (const listener of this.listeners) listener()
  }
}

export class ModelsSettingsStore {
  readonly store = new Snapshot<ModelsSettingsState>({ status: 'idle', error: null, credentialError: null, writable: false, rows: [], namespaces: new Map() })
  private generation = 0
  private pending: Promise<void> | undefined

  constructor(private readonly rpc: RpcCaller, readonly schema: SettingsSchemaOperations, private readonly describeFace: SettingsDescribeMirror) {
    describeFace.subscribe(() => {
      if (this.store.getSnapshot().status !== 'idle') void this.load()
    })
  }

  dispose(): void {
    this.generation += 1
  }

  load(): Promise<void> {
    const generation = ++this.generation
    const pending = this.read(generation)
    this.pending = pending
    return pending
  }

  /** Localized label for one auxiliary task declaration (dsh `slotLabel`). */
  slotLabel(label: LocalizedText): string {
    return resolveLocalizedText(label)
  }

  /** Revalidate the settings mirror and model discovery together for the
   * auxiliary retry action (dsh `reloadAuxiliary`). */
  async reloadAuxiliary(): Promise<string | null> {
    await this.describeFace.load()
    await this.load()
    const state = this.store.getSnapshot()
    if (state.auxiliary !== undefined && 'error' in state.auxiliary) return state.auxiliary.error
    return state.error
  }

  private async readCatalog(): Promise<CatalogResult> {
    try {
      return { catalog: await readModelCatalog(this.rpc) }
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) }
    }
  }

  private async read(generation: number): Promise<void> {
    this.store.update(state => { state.status = 'loading'; state.error = null })
    try {
      await this.describeFace.ensure()
      const [registered, declared] = await Promise.all([llmListProviders(this.rpc), llmListConfigurableProviders(this.rpc)])
      const mirrored = this.describeFace.getSnapshot()
      if (mirrored.view === undefined) throw unavailableError(mirrored.error ?? 'settings describe returned no view')
      if (generation !== this.generation) return
      const namespaces = new Map(mirrored.view.namespaces.map(view => [view.ns, view]))
      const rows: ProviderRow[] = joinProviderDirectory(registered, declared).map(entry => {
        const namespace = namespaces.get(entry.settingsNs)
        return {
          entry,
          configured: namespace !== undefined && (entry.settingsPath.length === 0 || this.schema.getPath(namespace.value, entry.settingsPath) !== undefined),
          removable: namespace !== undefined && entry.settingsPath.length > 0 && this.schema.hasPath(namespace.user, entry.settingsPath) && !this.schema.hasPath(namespace.base, entry.settingsPath),
          apiKeyEnv: apiKeyEnvOf(namespace, entry.settingsPath, this.schema),
          credential: undefined,
        }
      })
      const refs = [...new Set(rows.flatMap(row => row.apiKeyEnv === undefined ? [deriveKeyRef(row.entry.provider), ...row.entry.nativeAuth?.env ?? []] : [row.apiKeyEnv]))]
      const credentials: Record<string, CredentialInfo> = {}
      let credentialError: string | null = null
      try {
        for (let index = 0; index < refs.length; index += 64) Object.assign(credentials, await credentialsDescribe(this.rpc, refs.slice(index, index + 64)))
      } catch (error) { credentialError = error instanceof Error ? error.message : String(error) }
      if (generation !== this.generation) return
      const auxiliaryResult = namespaces.has(AUXILIARY_NS) ? await this.readCatalog() : undefined
      if (generation !== this.generation) return
      const auxiliary = auxiliaryOf(namespaces, auxiliaryResult)
      this.store.update(state => {
        state.status = 'ready'
        state.error = null
        state.credentialError = credentialError
        state.writable = mirrored.view?.writable === true
        state.namespaces = namespaces
        if (auxiliary === undefined) delete state.auxiliary
        else state.auxiliary = auxiliary
        state.rows = rows.map(row => ({
          ...row,
          credential: credentials[row.apiKeyEnv ?? deriveKeyRef(row.entry.provider)],
          ...credentialError === null ? { credentialChecks: credentials } : {},
        }))
      })
    } catch (error) {
      if (generation === this.generation) this.store.update(state => { state.status = 'error'; state.error = error instanceof Error ? error.message : String(error) })
    } finally {
      if (this.pending === undefined) return
      this.pending = undefined
    }
  }
}

function auxiliaryOf(
  namespaces: ReadonlyMap<string, SettingsNamespaceView>,
  result: CatalogResult | undefined,
): AuxiliarySettings | undefined {
  const namespace = namespaces.get(AUXILIARY_NS)
  if (namespace === undefined || result === undefined) return undefined
  if ('error' in result) return result
  if (result.catalog.auxiliarySlots === undefined) return undefined
  return { catalog: result.catalog, namespace }
}

export function providerUsable(row: ProviderRow): boolean {
  return row.entry.active && (row.apiKeyEnv === undefined || row.credential?.configured === true)
}


