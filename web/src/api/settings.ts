/** The settings call face (W6-d; appendix v3 §11.3 rows 407-411).
 *
 * Five unary calls over the shared `/api` envelope. The types are the wire
 * documents fr-web-api forwards verbatim from `fr-settings` (the dsh
 * `api/settings-controller` namespace view); the module fabricates no field
 * the backend did not send.
 */

import { callApi } from './rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The namespace the describe answer carries (the dsh `settings` face). */
export const SETTINGS_NAMESPACE = 'settings'

/** One secret slot the describe walk stripped from `value`/`user`
 * (PRD 19.2 条 51: fr keys off declared field names, not a schema role). */
export interface SettingsSecretSlot {
  readonly path: readonly string[]
  readonly set: boolean
}

/** One namespace view (the dsh `SettingsNamespaceView` key order). */
export interface SettingsNamespaceView {
  readonly ns: string
  readonly autoGenerate: boolean
  /** The fr-schema JSON Schema projection; `null` for a row without a
   * declaration (a write reply can address such a row). */
  readonly schema: unknown
  readonly value: unknown
  readonly base: unknown
  readonly user: unknown
  readonly applies: string
  readonly secrets: readonly SettingsSecretSlot[]
  readonly revision: number
}

/** The describe answer (the dsh `SettingsDescribeValue`). */
export interface SettingsDescribeValue {
  readonly writable: boolean
  readonly hasDocument: boolean
  readonly namespaces: readonly SettingsNamespaceView[]
}

/** One path edit (the dsh `SettingsPathOpView`). */
export type SettingsPathOp =
  | { readonly op: 'set', readonly path: readonly string[], readonly value: unknown }
  | { readonly op: 'unset', readonly path: readonly string[] }

/** Read every registered namespace (the settings page's one read). */
export async function settingsDescribe(rpc: RpcCaller, signal?: AbortSignal): Promise<SettingsDescribeValue> {
  const value = await callApi<SettingsDescribeValue>(rpc, 'settings/describe', {}, signal)
  return {
    writable: value.writable === true,
    hasDocument: value.hasDocument === true,
    namespaces: Array.isArray(value.namespaces) ? value.namespaces : [],
  }
}

/** Merge a patch into one namespace's stored user section. */
export async function settingsUpdate(
  rpc: RpcCaller,
  ns: string,
  patch: Record<string, unknown>,
  expectedRevision?: number,
  signal?: AbortSignal,
): Promise<SettingsNamespaceView> {
  return callApi<SettingsNamespaceView>(
    rpc,
    'settings/update',
    { ns, patch, ...expectedRevision === undefined ? {} : { expectedRevision } },
    signal,
  )
}

/** Replace one namespace's stored user section wholesale. */
export async function settingsReplace(
  rpc: RpcCaller,
  ns: string,
  section: Record<string, unknown>,
  expectedRevision?: number,
  signal?: AbortSignal,
): Promise<SettingsNamespaceView> {
  return callApi<SettingsNamespaceView>(
    rpc,
    'settings/replace',
    { ns, section, ...expectedRevision === undefined ? {} : { expectedRevision } },
    signal,
  )
}

/** Apply path-addressed edits to one namespace's stored user section. */
export async function settingsMutate(
  rpc: RpcCaller,
  ns: string,
  ops: readonly SettingsPathOp[],
  expectedRevision?: number,
  signal?: AbortSignal,
): Promise<SettingsNamespaceView> {
  return callApi<SettingsNamespaceView>(
    rpc,
    'settings/mutate',
    { ns, ops, ...expectedRevision === undefined ? {} : { expectedRevision } },
    signal,
  )
}

/** Materialize the settings document and hand it to the desktop opener
 * (owner-only in the UI: a non-owner browser cannot open a host path). */
export async function settingsOpenDocument(rpc: RpcCaller, signal?: AbortSignal): Promise<boolean> {
  const value = await callApi<{ readonly opened?: boolean }>(rpc, 'settings/openSettingsDocument', {}, signal)
  return value.opened === true
}

/** One credential reference's presence facts (the dsh `CredentialInfo`). */
export interface CredentialInfo {
  readonly configured: boolean
  readonly source?: string
  readonly writable: boolean
}

/** Describe a batch of credential references (the dsh `credentials.describe`). */
export async function credentialsDescribe(
  rpc: RpcCaller,
  refs: readonly string[],
  signal?: AbortSignal,
): Promise<Readonly<Record<string, CredentialInfo>>> {
  return callApi<Readonly<Record<string, CredentialInfo>>>(rpc, 'credentials/describe', { refs }, signal)
}

/** Store one credential literal under its reference. */
export async function credentialsSet(rpc: RpcCaller, ref: string, value: string, signal?: AbortSignal): Promise<void> {
  await callApi<unknown>(rpc, 'credentials/set', { ref, value }, signal)
}

/** Remove one credential reference (idempotent). */
export async function credentialsUnset(rpc: RpcCaller, ref: string, signal?: AbortSignal): Promise<void> {
  await callApi<unknown>(rpc, 'credentials/unset', { ref }, signal)
}

/** One live provider route (the dsh `LlmProviderInfo`). */
export interface LlmProviderInfo {
  readonly id: string
  readonly name: string
}

/** One declared configurable provider (the dsh `LlmConfigurableProvider`). */
export interface LlmConfigurableProvider {
  readonly provider: string
  readonly displayName: string
  readonly settingsNs: string
  readonly settingsPath: readonly string[]
  readonly declared?: boolean
  readonly defaultBaseURL?: string
  readonly baseURLEnv?: readonly string[]
  readonly error?: string
}

export interface LlmNativeAuth {
  readonly env: readonly string[]
  readonly oauth?: boolean
}

/** The registered provider routes. */
export async function llmListProviders(rpc: RpcCaller, signal?: AbortSignal): Promise<readonly LlmProviderInfo[]> {
  const value = await callApi<{ readonly providers?: readonly LlmProviderInfo[] }>(rpc, 'llm/listProviders', {}, signal)
  return Array.isArray(value.providers) ? value.providers : []
}

/** Every declared configurable provider, active or dormant. */
export async function llmListConfigurableProviders(
  rpc: RpcCaller,
  signal?: AbortSignal,
): Promise<readonly LlmConfigurableProvider[]> {
  const value = await callApi<{ readonly providers?: readonly LlmConfigurableProvider[] }>(
    rpc,
    'llm/listConfigurableProviders',
    {},
    signal,
  )
  return Array.isArray(value.providers) ? value.providers : []
}

/** One discovered model candidate (the dsh `LlmDiscoveredModel`). */
export interface LlmDiscoveredModel {
  readonly id: string
  readonly name?: string
  readonly description?: string
  readonly contextWindow?: number
  readonly maxTokens?: number
  readonly inputModalities?: readonly string[]
}

export interface LlmModelDiscoveryRequest {
  readonly provider?: string
  readonly baseURL?: string
  readonly api?: string
  readonly apiKey?: string
  readonly apiKeyEnv?: string
}

/** Interrogate one draft provider endpoint (the dsh `llm.remoteDiscoverModels`). */
export async function llmDiscoverModels(
  rpc: RpcCaller,
  settingsNs: string,
  request: unknown,
  signal?: AbortSignal,
): Promise<readonly LlmDiscoveredModel[]> {
  const value = await callApi<unknown>(rpc, 'llm/remoteDiscoverModels', { settingsNs, request }, signal)
  if (Array.isArray(value)) return value as readonly LlmDiscoveredModel[]
  const wrapped = value as { readonly models?: readonly LlmDiscoveredModel[] }
  return Array.isArray(wrapped.models) ? wrapped.models : []
}
