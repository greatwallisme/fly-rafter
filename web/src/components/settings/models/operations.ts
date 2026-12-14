/**
 * The Host reads and writes the Models cards perform, as callbacks built in the
 * plugin body. Cards receive these instead of a context: the outcomes name what
 * a card renders — a stored view, a stale revision, a refusal message — so the
 * failure codes and Remote namespaces stay in the apply world.
 */

import type {
  LlmDiscoveredModel, LlmModelDiscoveryRequest, SettingsNamespaceView, SettingsPathOp,
} from '../../../api/settings.ts'
import type { RpcCaller } from '../../../transport/rpc.ts'
import type { SettingsDescribeMirror } from '../../../state/settings-mirror.ts'
import { ApiError } from '../../../api/rpc.ts'
import { credentialsSet, credentialsUnset, llmDiscoverModels, settingsMutate } from '../../../api/settings.ts'

/** What one namespace write answered. */
export type SettingsWriteOutcome =
  /** Committed; the view carries the stored user subtree and the new revision. */
  | { readonly kind: 'written'; readonly view: SettingsNamespaceView }
  /**
   * The stored revision moved after the card read it, so the draft is stale.
   * The message stays for callers that report the Host diagnostic as it is.
   */
  | { readonly kind: 'conflict'; readonly message: string }
  /** Any other refusal, with the Host's own diagnostic. */
  | { readonly kind: 'refused'; readonly message: string }

/** What one endpoint interrogation answered. */
export type ModelDiscoveryOutcome =
  /** The candidates the provider disclosed, in its own order. */
  | { readonly kind: 'found'; readonly models: readonly LlmDiscoveredModel[] }
  /** The interrogation was refused, with the Host's own diagnostic. */
  | { readonly kind: 'refused'; readonly message: string }

/** The Host operations the Models page and its cards invoke. */
export interface ModelsOperations {
  /**
   * Store one credential literal under its reference.
   * @param ref - credential reference name.
   * @param value - the literal to store.
   * @returns the refusal message, or undefined once stored.
   */
  storeCredential(ref: string, value: string): Promise<string | undefined>
  /**
   * Remove one credential reference (idempotent).
   * @param ref - credential reference name.
   * @returns the refusal message, or undefined once removed.
   */
  removeCredential(ref: string): Promise<string | undefined>
  /**
   * Apply path operations to one settings namespace.
   * @param ns - settings namespace identity.
   * @param ops - ordered path operations against the stored section, as the
   * wire takes them (the Remote signature owns the array).
   * @param expectedRevision - revision the draft was opened at, or undefined to write unfenced.
   * @returns the write outcome the card renders from.
   */
  writeSettings(
    ns: string,
    ops: SettingsPathOp[],
    expectedRevision: number | undefined,
  ): Promise<SettingsWriteOutcome>
  /**
   * Ask a provider endpoint what models it serves.
   * @param settingsNs - namespace whose adapter family answers.
   * @param request - endpoint facts as the form currently shows them.
   * @returns the candidates, or the refusal.
   */
  discoverModels(settingsNs: string, request: LlmModelDiscoveryRequest): Promise<ModelDiscoveryOutcome>
}

/**
 * Bind copied cards to fr's JSON RPC and shared describe mirror.
 */
function failureText(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

export function createModelsOperations(rpc: RpcCaller, mirror: SettingsDescribeMirror): ModelsOperations {
  return {
    storeCredential: async (ref, value) => {
      try { await credentialsSet(rpc, ref, value); return undefined } catch (error) { return failureText(error) }
    },
    removeCredential: async (ref) => {
      try { await credentialsUnset(rpc, ref); return undefined } catch (error) { return failureText(error) }
    },
    writeSettings: async (ns, ops, expectedRevision) => {
      try {
        const view = await settingsMutate(rpc, ns, ops, expectedRevision)
        mirror.acceptView(view)
        return { kind: 'written', view }
      } catch (error) {
        const text = failureText(error)
        return error instanceof ApiError && error.code === 'settings/conflict'
          ? { kind: 'conflict', message: text }
          : { kind: 'refused', message: text }
      }
    },
    discoverModels: async (settingsNs, request) => {
      try {
        return { kind: 'found', models: await llmDiscoverModels(rpc, settingsNs, request) }
      } catch (error) {
        return { kind: 'refused', message: failureText(error) }
      }
    },
  }
}
