/** The api-key readiness join for the first-run Models onboarding (the dsh
 * `ui-settings-models/src/client/store.ts` `onboardingReadiness` +
 * `providerUsable`, ported for fr's api-key-only model — the hosted-account
 * arm is gone by ruling, so readiness is the api-key join alone).
 *
 * Readiness derives only from the shared Models join: any provider the user
 * can already talk to ends the first-run step; only a user with none is
 * offered the official DeepSeek key editor. */

import {
  credentialsDescribe,
  llmListConfigurableProviders,
  llmListProviders,
  type CredentialInfo,
  type LlmConfigurableProvider,
  type LlmProviderInfo,
  type SettingsNamespaceView,
} from '../../api/settings.ts'
import { apiKeyRefOf, joinProviderDirectory, type ProviderDirectoryEntry } from '../settings/sections/ModelsSection.tsx'
import type { RpcCaller } from '../../transport/rpc.ts'

/** One joined provider row (the dsh `ProviderRow`, api-key arm). */
export interface OnboardingProviderRow {
  readonly entry: ProviderDirectoryEntry
  /** The credential reference the route names (or the derived name). */
  readonly apiKeyEnv: string
  readonly credential: CredentialInfo | undefined
}

/** The onboarding decision derived from the Models join. */
export type OnboardingReadiness =
  | { readonly kind: 'loading' }
  | { readonly kind: 'provider-ready' }
  | { readonly kind: 'credential-missing', readonly ref: string, readonly displayName: string }
  | { readonly kind: 'unavailable' }

/** Whether one row already names a usable api-key credential (the dsh
 * `providerUsable`, account arm removed). */
export function providerUsable(row: OnboardingProviderRow): boolean {
  if (!row.entry.active) return false
  if (row.apiKeyEnv === '') return true
  return row.credential?.configured === true
}

/** The official DeepSeek provider row (the dsh onboarding target: provider
 * `deepseek-official`, settings ns `llm-deepseek`, root path). */
export function onboardingRow(rows: readonly OnboardingProviderRow[]): OnboardingProviderRow | undefined {
  return rows.find((candidate) =>
    candidate.entry.provider === 'deepseek-official'
    && candidate.entry.settingsNs === 'llm-deepseek'
    && candidate.entry.settingsPath.length === 0)
}

/** Derive the first-run readiness from the joined rows. */
export function onboardingReadiness(rows: readonly OnboardingProviderRow[]): OnboardingReadiness {
  if (rows.some(providerUsable)) return { kind: 'provider-ready' }
  const row = onboardingRow(rows)
  if (row === undefined) return { kind: 'provider-ready' } // no official route to offer: nothing to block on
  if (!row.entry.active) return { kind: 'unavailable' }
  if (row.credential?.configured === true) return { kind: 'provider-ready' }
  return { kind: 'credential-missing', ref: row.apiKeyEnv, displayName: row.entry.displayName }
}

/** Join the live routes, the configurable directory, and the referenced
 * credentials (the same join the Models page runs). */
export async function loadOnboardingRows(
  rpc: RpcCaller,
  namespaces: readonly SettingsNamespaceView[],
): Promise<OnboardingProviderRow[]> {
  const [registered, directory] = await Promise.all([
    llmListProviders(rpc),
    llmListConfigurableProviders(rpc),
  ])
  const joined: readonly ProviderDirectoryEntry[] = joinProviderDirectory(registered as readonly LlmProviderInfo[], directory as readonly LlmConfigurableProvider[])
  const refs = joined.map((entry) => apiKeyRefOf(entry, namespaces.find((row) => row.ns === entry.settingsNs)?.value))
  const unique = [...new Set(refs)].filter((ref) => ref !== '')
  const credentials = unique.length === 0 ? {} : await credentialsDescribe(rpc, unique)
  return joined.map((entry, index) => ({
    entry,
    apiKeyEnv: refs[index] ?? '',
    credential: credentials[refs[index] ?? ''],
  }))
}
