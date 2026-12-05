/** The models section (W6-d; the dsh
 * `ui-settings-models/src/client/store.ts` join transcribed, with the schema
 * reads adapted to fr's JSON Schema projection).
 *
 * One snapshot joins three sources: the live provider routes, the declared
 * configurable directory, and the referenced credentials. The host stays the
 * single fact source — every mutation writes through the wire and the section
 * re-renders from the next describe.
 */

import type { JSX } from 'react'
import type {
  CredentialInfo,
  LlmConfigurableProvider,
  LlmDiscoveredModel,
  LlmProviderInfo,
} from '../../../api/settings.ts'
import { getPath } from '../schema-form.ts'
import { SettingsSecretField } from '../fields.tsx'

/** One provider row after joining the configurable directory with live
 * routes (the dsh `ProviderDirectoryEntry`). */
export interface ProviderDirectoryEntry {
  readonly provider: string
  readonly displayName: string
  readonly settingsNs: string
  readonly settingsPath: readonly string[]
  readonly active: boolean
  readonly declared?: boolean
  readonly defaultBaseURL?: string
  readonly baseURLEnv?: readonly string[]
  readonly error?: string
}

/** One provider row the section renders (the dsh `ProviderRow`). */
export interface ProviderRow {
  readonly entry: ProviderDirectoryEntry
  /** Credential reference the resolved profile names, or the derived one. */
  readonly apiKeyEnv: string
  /** Credential state for {@link apiKeyEnv}, once described. */
  readonly credential: CredentialInfo | undefined
}

/** Join declared configurable providers with the currently registered routes
 * (the dsh `joinProviderDirectory`, verbatim ordering). */
export function joinProviderDirectory(
  registered: readonly LlmProviderInfo[],
  directory: readonly LlmConfigurableProvider[],
): ProviderDirectoryEntry[] {
  const active = new Set(registered.map(provider => provider.id))
  const declared = new Set(directory.map(entry => entry.provider))
  const rows: ProviderDirectoryEntry[] = directory.map(entry => ({
    provider: entry.provider,
    displayName: entry.displayName,
    settingsNs: entry.settingsNs,
    settingsPath: [...entry.settingsPath],
    active: active.has(entry.provider),
    ...entry.declared === undefined ? {} : { declared: entry.declared },
    ...entry.defaultBaseURL === undefined ? {} : { defaultBaseURL: entry.defaultBaseURL },
    ...entry.baseURLEnv === undefined ? {} : { baseURLEnv: entry.baseURLEnv },
    ...entry.error === undefined ? {} : { error: entry.error },
  }))
  for (const provider of registered) {
    if (declared.has(provider.id)) continue
    rows.push({
      provider: provider.id,
      displayName: provider.name,
      settingsNs: '',
      settingsPath: [],
      active: true,
    })
  }
  const rank = (provider: string): number =>
    provider === 'deepseek-account' ? 0 : provider === 'deepseek-official' ? 1 : 2
  return rows.toSorted((left, right) => rank(left.provider) - rank(right.provider))
}

/** The conventional credential reference for a provider route (the dsh
 * `deriveKeyRef`): used when the profile names no reference. */
export function deriveKeyRef(provider: string): string {
  return `${provider.toUpperCase().replace(/[^A-Z0-9]+/g, '_')}_API_KEY`
}

/** The credential reference a resolved profile names (`api-key-env`), or the
 * derived name when the profile carries none. */
export function apiKeyRefOf(
  row: ProviderDirectoryEntry,
  namespaceValue: unknown,
): string {
  const profile = getPath(namespaceValue, row.settingsPath)
  if (typeof profile === 'object' && profile !== null && !Array.isArray(profile)) {
    const declared = (profile as Record<string, unknown>)['api-key-env']
    if (typeof declared === 'string' && declared.length > 0) return declared
  }
  return deriveKeyRef(row.provider)
}

/** The section's presentation inputs. */
export interface ModelsSectionProps {
  readonly rows: readonly ProviderRow[]
  /** Whether the describe answer accepts writes. */
  readonly writable: boolean
  /** Whether the credential read failed (rows stay usable). */
  readonly credentialError: string | null
  /** Discovery outcomes per provider (absent until interrogated). */
  readonly discovery: Readonly<Record<string, readonly LlmDiscoveredModel[]>>
  /** Stage one credential literal. */
  readonly onStoreCredential: (ref: string, value: string) => void
  /** Remove one credential reference. */
  readonly onRemoveCredential: (ref: string) => void
  /** Interrogate one provider's endpoint for its models. */
  readonly onDiscover: (provider: string, settingsNs: string) => void
  /** One credential draft per reference (the write-only control's text). */
  readonly credentialDrafts: Readonly<Record<string, string>>
  readonly onCredentialDraft: (ref: string, text: string) => void
}

/** Render the models section. */
export function ModelsSection(props: ModelsSectionProps): JSX.Element {
  return (
    <div className="settingsSection">
      <div className="settingsSectionHead">
        <h2 className="settingsSectionTitle">模型</h2>
        <p className="settingsSectionDesc">提供方目录与凭据；模型与推理档由行的声明驱动</p>
      </div>
      {props.credentialError !== null
        ? <p className="settingsWarn" role="status">凭据读取失败：{props.credentialError}</p>
        : null}
      <div className="settingsProviderList">
        {props.rows.length === 0
          ? <p className="settingsEmpty">当前装配没有声明任何可配置提供方</p>
          : props.rows.map(row => (
            <ProviderCard
              key={row.entry.provider}
              row={row}
              discovered={props.discovery[row.entry.provider]}
              draft={props.credentialDrafts[row.apiKeyEnv] ?? ''}
              writable={props.writable}
              onDraft={text => {
                props.onCredentialDraft(row.apiKeyEnv, text)
              }}
              onStore={() => {
                props.onStoreCredential(row.apiKeyEnv, props.credentialDrafts[row.apiKeyEnv] ?? '')
              }}
              onRemove={() => {
                props.onRemoveCredential(row.apiKeyEnv)
              }}
              onDiscover={() => {
                props.onDiscover(row.entry.provider, row.entry.settingsNs)
              }}
            />
          ))}
      </div>
    </div>
  )
}

/** One provider card. */
function ProviderCard(props: {
  readonly row: ProviderRow
  readonly discovered: readonly LlmDiscoveredModel[] | undefined
  readonly draft: string
  readonly writable: boolean
  readonly onDraft: (text: string) => void
  readonly onStore: () => void
  readonly onRemove: () => void
  readonly onDiscover: () => void
}): JSX.Element {
  const { row } = props
  const configured = row.credential?.configured === true
  // The dsh `savedCredential = source === 'file'`: a stored-file key earns the
  // "saved" wording and the removable action; an env-only fallback does not.
  const savedCredential = row.credential?.source === 'file'
  return (
    <div className="settingsProviderCard">
      <div className="settingsProviderHead">
        <span className="settingsProviderName">{row.entry.displayName}</span>
        <span className={row.entry.active ? 'settingsTag' : 'settingsTagQuiet'}>
          {row.entry.active ? '已启用' : '未启用'}
        </span>
        {row.entry.settingsNs === '' ? null : <code className="settingsProviderNs">{row.entry.settingsNs}</code>}
      </div>
      {row.entry.error === undefined ? null : <p className="settingsInvalid">{row.entry.error}</p>}
      {row.entry.settingsNs === ''
        ? <p className="settingsHint">此提供方只在路由面出现，没有设置行可编</p>
        : (
          <>
            <SettingsSecretField
              id={`settings-key-${row.entry.provider}`}
              label="API 密钥"
              text={props.draft}
              placeholder={savedCredential
                ? '留空使用已保存凭据'
                : `留空使用环境认证（${row.apiKeyEnv}）`}
              help={`优先使用已保存的凭据。环境后备按以下顺序读取：${row.apiKeyEnv}。`}
              configured={configured}
              savedCredential={savedCredential}
              stateLabel={configured ? '已配置' : '未配置'}
              hint="凭据只写不回显；留空保存即保持现状"
              disabled={!props.writable}
              onEdit={props.onDraft}
            />
            <div className="settingsProviderActions">
              <div className="settingsProviderActionsSecondary">
                <button type="button" className="settingsSecondary" disabled={!props.writable || !savedCredential} onClick={props.onRemove}>
                  移除凭据
                </button>
                <button type="button" className="settingsSecondary" disabled={!props.writable} onClick={props.onDiscover}>
                  发现模型
                </button>
              </div>
              <button type="button" className="settingsSave" disabled={!props.writable || props.draft.trim() === ''} onClick={props.onStore}>
                保存凭据
              </button>
            </div>
            {props.discovered === undefined ? null : (
              <div className="settingsDiscovery">
                <p className="settingsHint">端点披露的候选（{props.discovered.length}）</p>
                <ul className="settingsModelList">
                  {props.discovered.map(model => (
                    <li key={model.id} className="settingsModelRow">
                      <span>{model.name ?? model.id}</span>
                      <code>{model.id}</code>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </>
        )}
    </div>
  )
}
