/** The settings page container (W6-d): the describe mirror, one card per
 * fr assembly row, and the appearance/plugins sections the page owns.
 *
 * This is the fr counterpart of dsh's twelve settings packages assembled into
 * one page: the mirror's invalidations, the per-row staged forms, and the
 * model directory join live here so the section components stay presentational.
 * A row the deployment does not serve renders its unavailable line; the page
 * never fabricates a namespace.
 */

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type JSX } from 'react'
import {
  credentialsDescribe,
  credentialsSet,
  credentialsUnset,
  llmDiscoverModels,
  llmListConfigurableProviders,
  llmListProviders,
  settingsDescribe,
  settingsMutate,
  settingsOpenDocument,
  type CredentialInfo,
  type LlmDiscoveredModel,
  type SettingsNamespaceView,
} from '../../api/settings.ts'
import { ApiError } from '../../api/rpc.ts'
import type { RpcCaller } from '../../transport/rpc.ts'
import { SettingsDescribeMirror } from '../../state/settings-mirror.ts'
import type { MutateWrite } from '../../state/config-form.ts'
import { getPath } from './schema-form.ts'
import { useSettingsCard } from './use-settings-card.ts'
import {
  schemaFieldSpecs,
  SchemaSection,
  type SchemaSectionState,
} from './SchemaSection.tsx'
import { SettingsForm } from './SettingsForm.tsx'
import { ModelsSection, apiKeyRefOf, joinProviderDirectory, type ProviderRow } from './sections/ModelsSection.tsx'
import { AppearanceSection } from './sections/AppearanceSection.tsx'
import { AgentPresetSection } from './sections/AgentPresetSection.tsx'
import { PluginInventoryCard } from '../PluginInventoryCard.tsx'
import { isOwnerPage, SECTION_ORDER, SettingsRoot, type SettingsSectionRow } from './SettingsRoot.tsx'

/** The page's presentation inputs. */
export interface SettingsPageProps {
  /** The rpc face; absent renders the loading state forever (honest: no
   * client, no read). */
  readonly rpc: RpcCaller | undefined
  /** The open flag and active section (owned by the caller so a sidebar entry
   * or a slash command can open the page). */
  readonly open: boolean
  readonly activeId: string | undefined
  readonly onSelect: (id: string) => void
  readonly onClose: () => void
  /** Live invalidation subscriptions (the four forwarded events). */
  readonly invalidations?: SettingsInvalidations
}

/** The invalidation face the page subscribes to (injected so the transport
 * stays outside this module). */
export interface SettingsInvalidations {
  subscribe(event: string, listener: () => void): () => void
}

/** The four forwarded notifications that refresh the describe mirror. */
export const SETTINGS_INVALIDATION_EVENTS: readonly string[] = [
  'settings/document-updated',
  'credentials/record-updated',
  'credentials/reference-updated',
  'llm/adapters-updated',
]

/** Each section's row id and heading (the fr assembly-row registry). */
const SECTION_SPECS = [
  { id: 'web', ns: 'web-entry', label: 'Web 服务', order: SECTION_ORDER.web },
  { id: 'models', ns: undefined, label: '模型', order: SECTION_ORDER.models },
  { id: 'agent-preset', ns: undefined, label: 'Agent preset', order: SECTION_ORDER.agentPreset },
  { id: 'approval', ns: 'approval-policy', label: '审批', order: SECTION_ORDER.approval },
  { id: 'sandbox', ns: 'sandbox', label: '沙箱', order: SECTION_ORDER.sandbox },
  { id: 'compaction', ns: 'compaction', label: '压缩', order: SECTION_ORDER.compaction },
  { id: 'agent-loop', ns: 'agent-loop', label: 'Agent 循环', order: SECTION_ORDER.agentLoop },
  { id: 'shell', ns: 'shell', label: 'Shell', order: SECTION_ORDER.shell },
  { id: 'subagent', ns: 'subagent', label: '子代理', order: SECTION_ORDER.subagent },
  { id: 'web-tools', ns: 'tools-builtin', label: 'Web 工具', order: SECTION_ORDER.webTools },
  { id: 'appearance', ns: undefined, label: '外观', order: SECTION_ORDER.appearance },
  { id: 'plugins', ns: undefined, label: '插件', order: SECTION_ORDER.plugins },
] as const

/** The settings page. */
export function SettingsPage(props: SettingsPageProps): JSX.Element | null {
  const rpc = props.rpc
  const mirror = useMemo(() => {
    if (rpc === undefined) return undefined
    return new SettingsDescribeMirror(() => settingsDescribe(rpc))
  }, [rpc])
  useEffect(() => {
    if (mirror === undefined) return
    void mirror.ensure()
  }, [mirror])
  useEffect(() => {
    if (mirror === undefined || props.invalidations === undefined) return
    const disposers = SETTINGS_INVALIDATION_EVENTS.map(event => props.invalidations?.subscribe(event, () => {
      void mirror.load()
    }))
    return () => {
      for (const dispose of disposers) if (dispose !== undefined) dispose()
    }
  }, [mirror, props.invalidations])

  const describeView = useMirrorView(mirror)
  const mutate = useCallback<MutateWrite>(async (ns, ops, expectedRevision) => {
    if (rpc === undefined) throw new Error('settings page has no rpc face')
    return settingsMutate(rpc, ns, ops, expectedRevision)
  }, [rpc])
  const rows: SettingsSectionRow[] = []
  if (mirror !== undefined) {
    for (const spec of SECTION_SPECS) {
      if (spec.ns !== undefined) {
        // Only a served namespace renders an editable card; an absent row is
        // shown by the section's own unavailable line (still listed, so the
        // page says the setting exists but this deployment does not serve it).
        rows.push({
          id: spec.id,
          order: spec.order,
          label: spec.label,
          ns: spec.ns,
          render: () => (
            <SchemaCard
              title={spec.label}
              ns={spec.ns as string}
              mirror={mirror}
              mutate={mutate}
              writable={describeView?.writable === true}
            />
          ),
        })
        continue
      }
      if (spec.id === 'models') {
        rows.push({
          id: spec.id,
          order: spec.order,
          label: spec.label,
          render: () => (rpc === undefined
            ? <p className="settingsUnavailable" role="status">没有可用的连接，无法读取提供方目录</p>
            : <ModelsCard rpc={rpc} mirror={mirror} namespaces={describeView?.namespaces ?? []} writable={describeView?.writable === true} />),
        })
        continue
      }
      if (spec.id === 'appearance') {
        rows.push({ id: spec.id, order: spec.order, label: spec.label, render: () => <AppearanceSection /> })
        continue
      }
      if (spec.id === 'agent-preset') {
        rows.push({
          id: spec.id,
          order: spec.order,
          label: spec.label,
          render: () => (rpc === undefined
            ? <p className="settingsUnavailable" role="status">没有可用的连接</p>
            : <AgentPresetSection rpc={rpc} />),
        })
        continue
      }
      rows.push({
        id: spec.id,
        order: spec.order,
        label: spec.label,
        render: () => (rpc === undefined
          ? <p className="settingsUnavailable" role="status">没有可用的连接</p>
          : <PluginsCard rpc={rpc} />),
      })
    }
  }

  const owner = isOwnerPage()
  const actions = owner && rpc !== undefined
    ? <DocumentAction rpc={rpc} />
    : null

  return (
    <SettingsRoot
      rows={rows}
      open={props.open}
      activeId={props.activeId}
      onSelect={props.onSelect}
      onClose={props.onClose}
      actions={actions}
    />
  )
}

/** Subscribe to a mirror's snapshot (the store is external, so a shallow
 * `useSyncExternalStore` binding is enough). */
function useMirrorView(mirror: SettingsDescribeMirror | undefined): ReturnType<SettingsDescribeMirror['getSnapshot']>['view'] {
  const [, force] = useState(0)
  useEffect(() => {
    if (mirror === undefined) return
    return mirror.subscribe(() => {
      force(value => value + 1)
    })
  }, [mirror])
  return mirror?.getSnapshot().view
}

/** One schema-driven card bound to a namespace. */
function SchemaCard(props: {
  readonly title: string
  readonly ns: string
  readonly mirror: SettingsDescribeMirror
  readonly mutate: MutateWrite
  readonly writable: boolean
}): JSX.Element {
  const view = props.mirror.getSnapshot().view?.namespaces.find(row => row.ns === props.ns)
  const schema = useMemo(() => view?.schema ?? null, [view])
  const specs = useMemo(() => schemaFieldSpecs(schema), [schema])
  const card = useSettingsCard({ ns: props.ns, mirror: props.mirror, write: props.mutate, specs })
  // The pair is created in an effect (StrictMode-safe); the first frame renders
  // the same loading line the form shows while the namespace is unresolved.
  if (card === undefined) {
    return <p className="settingsUnavailable" role="status">正在读取设置…</p>
  }
  return <SchemaCardBody title={props.title} ns={props.ns} schema={schema} card={card} view={view} />
}

/** The schema card once its pair exists (a separate component so the hooks
 * below never run conditionally). */
function SchemaCardBody(props: {
  readonly title: string
  readonly ns: string
  readonly schema: unknown
  readonly card: NonNullable<ReturnType<typeof useSettingsCard>>
  readonly view: SettingsNamespaceView | undefined
}): JSX.Element {
  // The model's own spec set (not the render-current one): a namespace that
  // resolved after this card mounted rebuilds the model in an effect, and a
  // render between the two would otherwise read fields the live model does not
  // declare (`settings card has no field ...`).
  const state = useSectionState(props.card.model, props.card.specs)
  return (
    <SettingsForm
      state={state}
      onSave={() => {
        void props.card.model.save()
      }}
      onDiscard={() => {
        props.card.model.discard()
      }}
    >
      <SchemaSection
        title={props.title}
        description={props.view === undefined ? `装配行 ${props.ns} 不在本部署的 describe 结果中` : `装配行 ${props.ns}`}
        schema={props.schema}
        model={props.card.model}
        state={state}
      />
    </SettingsForm>
  )
}

/** The models card: the directory join plus credentials. */
function ModelsCard(props: {
  readonly rpc: RpcCaller
  readonly mirror: SettingsDescribeMirror
  readonly namespaces: readonly SettingsNamespaceView[]
  readonly writable: boolean
}): JSX.Element {
  const [rows, setRows] = useState<readonly ProviderRow[]>([])
  const [discovery, setDiscovery] = useState<Readonly<Record<string, readonly LlmDiscoveredModel[]>>>({})
  const [drafts, setDrafts] = useState<Readonly<Record<string, string>>>({})
  const [credentialError, setCredentialError] = useState<string | null>(null)
  const loaded = useRef(false)
  const load = useCallback(async () => {
    const [registered, directory] = await Promise.all([
      llmListProviders(props.rpc),
      llmListConfigurableProviders(props.rpc),
    ])
    const joined = joinProviderDirectory(registered, directory)
    const refs = joined.map(entry => {
      const nsRow = props.namespaces.find(row => row.ns === entry.settingsNs)
      return apiKeyRefOf(entry, nsRow?.value)
    })
    let credentials: Readonly<Record<string, CredentialInfo>> = {}
    let failure: string | null = null
    try {
      const unique = [...new Set(refs)].filter(ref => ref !== '')
      credentials = unique.length === 0 ? {} : await credentialsDescribe(props.rpc, unique)
    } catch (error) {
      failure = error instanceof ApiError ? error.message : String(error)
    }
    setCredentialError(failure)
    setRows(joined.map((entry, index) => ({
      entry,
      apiKeyEnv: refs[index] as string,
      credential: credentials[refs[index] as string],
    })))
    loaded.current = true
  }, [props.rpc, props.namespaces])
  useEffect(() => {
    // Fetch only after the card first opens: an unopened Models page must not
    // fetch on background invalidations.
    if (!loaded.current) void load()
  }, [load])

  const storeCredential = (ref: string, value: string): void => {
    void (async () => {
      try {
        await credentialsSet(props.rpc, ref, value)
        setDrafts(current => ({ ...current, [ref]: '' }))
        await load()
      } catch (error) {
        setCredentialError(error instanceof ApiError ? error.message : String(error))
      }
    })()
  }
  const removeCredential = (ref: string): void => {
    void (async () => {
      try {
        await credentialsUnset(props.rpc, ref)
        await load()
      } catch (error) {
        setCredentialError(error instanceof ApiError ? error.message : String(error))
      }
    })()
  }
  const discover = (provider: string, settingsNs: string): void => {
    void (async () => {
      try {
        // The draft request carries the provider route and, when the row's
        // profile declares one, its baseURL: fr's discovery answers the catalog
        // route directly and otherwise needs an endpoint to interrogate (a
        // provider alone refuses with "set a baseURL").
        const namespace = props.namespaces.find(row => row.ns === settingsNs)
        const profile = getPath(namespace?.value, ['providers', provider])
        const request: Record<string, unknown> = { provider }
        if (typeof profile === 'object' && profile !== null && !Array.isArray(profile)) {
          const baseUrl = (profile as Record<string, unknown>)['base-url']
          if (typeof baseUrl === 'string' && baseUrl !== '') request.baseURL = baseUrl
        }
        const found = await llmDiscoverModels(props.rpc, settingsNs, request)
        setDiscovery(current => ({ ...current, [provider]: found }))
      } catch (error) {
        setCredentialError(error instanceof ApiError ? error.message : String(error))
      }
    })()
  }

  return (
    <ModelsSection
      rows={rows}
      writable={props.writable}
      credentialError={credentialError}
      discovery={discovery}
      credentialDrafts={drafts}
      onStoreCredential={storeCredential}
      onRemoveCredential={removeCredential}
      onDiscover={discover}
      onCredentialDraft={(ref, text) => {
        setDrafts(current => ({ ...current, [ref]: text }))
      }}
    />
  )
}

/** The plugins card: the inventory tab plus the configure tab list. */
function PluginsCard(props: { readonly rpc: RpcCaller }): JSX.Element {
  return (
    <div className="settingsSection">
      <div className="settingsSectionHead">
        <h2 className="settingsSectionTitle">插件</h2>
        <p className="settingsSectionDesc">装配行只读快照；安装/移除按 PRD 19.2 条 26 返回结构化拒绝（无 npm 载体）</p>
      </div>
      <PluginInventoryCard rpc={props.rpc} />
    </div>
  )
}

/** The owner-only document opener. */
function DocumentAction(props: { readonly rpc: RpcCaller }): JSX.Element {
  const [failure, setFailure] = useState<string | null>(null)
  return (
    <div className="settingsDocumentAction">
      <button
        type="button"
        className="settingsReset"
        onClick={() => {
          void (async () => {
            try {
              await settingsOpenDocument(props.rpc)
              setFailure(null)
            } catch (error) {
              setFailure(error instanceof ApiError ? error.message : String(error))
            }
          })()
        }}
      >
        打开设置文档
      </button>
      {failure === null ? null : <p className="settingsInvalid" role="alert">{failure}</p>}
    </div>
  )
}

/** The section state every schema card renders from: one subscription that
 * rebuilds the shell plus every declared field's draft, so typing, resetting
 * and a landed save all repaint the card. */
function useSectionState(
  model: NonNullable<ReturnType<typeof useSettingsCard>>['model'],
  specs: ReturnType<typeof schemaFieldSpecs>,
): SchemaSectionState {
  const store = useMemo(
    () => model.bind((): SchemaSectionState => {
      const fields = new Map<string, { readonly text: string, readonly overridden: boolean, readonly invalid: boolean }>()
      for (const spec of specs) fields.set(spec.field, model.field(spec.field))
      return { ...model.shell(), fields }
    }),
    [model, specs],
  )
  return useSyncExternalStore(store.subscribe, store.getSnapshot)
}

