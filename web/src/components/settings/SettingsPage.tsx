/** The settings page container (W6-d): the describe mirror, one card per
 * fr assembly row, and the appearance/plugins sections the page owns.
 *
 * This is the fr counterpart of dsh's twelve settings packages assembled into
 * one page: the mirror's invalidations, the per-row staged forms, and the
 * model directory join live here so the section components stay presentational.
 * A row the deployment does not serve renders its unavailable line; the page
 * never fabricates a namespace.
 */

import { useCallback, useEffect, useMemo, useRef, useState, type JSX } from 'react'
import {
  credentialsDescribe,
  credentialsSet,
  credentialsUnset,
  llmDiscoverModels,
  llmListConfigurableProviders,
  llmListProviders,
  settingsDescribe,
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
import {
  SchemaCard,
  makeMutate,
  useMirrorView,
} from './NamespaceFormCard.tsx'
import { ModelsSection, apiKeyRefOf, joinProviderDirectory, type ProviderRow } from './sections/ModelsSection.tsx'
import { AppearanceSection } from './sections/AppearanceSection.tsx'
import { GeneralConversationSection } from './sections/GeneralConversationSection.tsx'
import { AgentPresetSection } from './sections/AgentPresetSection.tsx'
import { PluginInventoryCard } from '../PluginInventoryCard.tsx'
import { isOwnerPage, SECTION_ORDER, SettingsOverlay, type SettingsSectionRow } from './SettingsRoot.tsx'
import { ShortcutShell, type WebShortcuts } from '../shortcuts/ShortcutShell.tsx'
import { useChatPreferences } from '../chat-preferences.ts'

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
  readonly shortcuts: WebShortcuts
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
  { id: 'appearance', ns: undefined, label: '通用', order: SECTION_ORDER.appearance },
  { id: 'shortcuts', ns: undefined, label: '快捷键', order: SECTION_ORDER.shortcuts },
  { id: 'plugins', ns: undefined, label: '插件', order: SECTION_ORDER.plugins },
] as const

/** The settings page. */
export function SettingsPage(props: SettingsPageProps): JSX.Element | null {
  const rpc = props.rpc
  const preferences = useChatPreferences()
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
  const mutate = useMemo<MutateWrite>(() => makeMutate(rpc), [rpc])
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
        rows.push({ id: spec.id, order: spec.order, label: spec.label, render: () => <><AppearanceSection /><GeneralConversationSection /></> })
        continue
      }
      if (spec.id === 'shortcuts') {
        rows.push({
          id: spec.id,
          order: spec.order,
          label: spec.label,
          render: () => <ShortcutShell service={props.shortcuts} settings />,
        })
        continue
      }
      if (spec.id === 'agent-preset') {
        rows.push({
          id: spec.id,
          order: spec.order,
          label: spec.label,
          render: () => (rpc === undefined
            ? <p className="settingsUnavailable" role="status">没有可用的连接</p>
            : <AgentPresetSection rpc={rpc} codingView={preferences.codingView} />),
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
  if (mirror === undefined && props.open) {
    rows.push({ id: 'shortcuts', order: SECTION_ORDER.shortcuts, label: '快捷键', render: () => <ShortcutShell service={props.shortcuts} settings /> })
  }
  const actions = owner && rpc !== undefined
    ? <DocumentAction rpc={rpc} />
    : null

  return (
    <SettingsOverlay
      rows={rows}
      open={props.open}
      activeId={props.activeId}
      onSelect={props.onSelect}
      onClose={props.onClose}
      actions={actions}
    />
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
        className="settingsDocumentActionButton"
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

