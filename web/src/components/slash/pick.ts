/** The slash source's three pick paths, expressed as pure decisions over the
 * catalogue (W6-b, REQ-FR-WEB-W6B-4; dsh `ui-commands/src/client/service.ts`
 * `dispatch` / `matchSpace` / `matchEnter`).
 *
 * A pick produces one of three outcomes: a claim (a leading-input command
 * keeps its token in the draft and submits `/<name> <args>`), a detached
 * execute (a bare command consumes its token and runs `/<name>`), or an
 * owned action (a client contribution opens its surface). The host sees only
 * `commands/execute`.
 */

import { validationError } from '../../api/errors.ts'
import { BUILTIN_FACES, type HostDescriptor } from './catalogue.ts'

/** One pick outcome. */
export type PickOutcome =
  | { readonly kind: 'execute', readonly line: string }
  | { readonly kind: 'claim', readonly name: string, readonly token: string, readonly hint?: string }
  | { readonly kind: 'owned', readonly name: string }
  | undefined

/** The attachment refusal text (dsh `notice.attachmentsUnsupported`). */
export function attachmentsUnsupported(command: string): string {
  return `/${command} 不接受附件，请先移除附件`
}

/** The host descriptor named `name`, or undefined (a stale catalogue row). */
function findHost(catalog: readonly HostDescriptor[], name: string): HostDescriptor | undefined {
  return catalog.find(descriptor => descriptor.name === name)
}

/** Whether a contribution owns `name`. */
function isContribution(contributions: readonly string[], name: string): boolean {
  return contributions.includes(name)
}

/**
 * Build one leading-input claim (dsh `leadingClaim`): the draft keeps the
 * shown token, and the submitted line always uses the catalogue name.
 * @param descriptor - the resolved host descriptor declaring an input hint.
 * @param shown - the spelling written into the draft (localized token for a
 * menu pick, the typed spelling for Space and Enter).
 */
function leadingClaim(descriptor: HostDescriptor, shown: string): PickOutcome {
  return {
    kind: 'claim',
    name: descriptor.name,
    token: `/${shown} `,
    ...(descriptor.hint === undefined ? {} : { hint: descriptor.hint }),
  }
}

/**
 * The menu-pick column (dsh `dispatch`): contribution → owned; a host
 * command with an input hint → claim; a bare host command → detached
 * execute.
 * @param name - the picked row name.
 * @param claimShown - the localized token for a built-in descriptor.
 */
export function pickFromMenu(
  name: string,
  catalog: readonly HostDescriptor[],
  contributions: readonly string[],
  claimShown: (name: string) => string,
): PickOutcome {
  if (isContribution(contributions, name)) return { kind: 'owned', name }
  const descriptor = findHost(catalog, name)
  if (descriptor === undefined) return undefined
  if (descriptor.hint !== undefined) return leadingClaim(descriptor, claimShown(descriptor.name))
  return { kind: 'execute', line: `/${name}` }
}

/**
 * The space column (dsh `matchSpace`): only a leading-input host command
 * claims; everything else stays plain text.
 * @param token - the just-completed leading token, slash included.
 */
export function claimAtSpace(token: string, catalog: readonly HostDescriptor[], contributions: readonly string[]): PickOutcome {
  if (!token.startsWith('/')) return undefined
  const name = token.slice(1)
  if (isContribution(contributions, name)) return undefined
  const descriptor = findHost(catalog, name)
  if (descriptor === undefined || descriptor.hint === undefined) return undefined
  return leadingClaim(descriptor, name)
}

/** One Enter adjudication request. */
export interface EnterRequest {
  /** The full trimmed draft line. */
  readonly line: string
  /** How many attachments ride the submission. */
  readonly attachments: number
  /** Whether the command accepts attachments (host descriptors only). */
  readonly acceptsAttachments: (name: string) => boolean
}

/**
 * The Enter column (dsh `matchEnter`). A contribution only answers a bare
 * token (its surface owns any arguments). A host command with an input hint
 * claims its arguments; a bare host command executes detached. An
 * attachment-carrying submission resolves only through a command that
 * accepts attachments — every other route throws so the composer keeps the
 * draft and attachments intact.
 * @returns the outcome, or undefined when the line is not a command for this
 * source.
 * @throws Error with the attachment refusal text.
 */
export function matchEnter(
  request: EnterRequest,
  catalog: readonly HostDescriptor[],
  contributions: readonly string[],
): PickOutcome {
  const trimmed = request.line.trim()
  if (!trimmed.startsWith('/')) return undefined
  const separator = trimmed.search(/\s/u)
  const token = separator === -1 ? trimmed : trimmed.slice(0, separator)
  const bare = separator === -1
  const typedName = token.slice(1)
  if (typedName === '') return undefined
  if (isContribution(contributions, typedName)) {
    if (!bare) return undefined
    return { kind: 'owned', name: typedName }
  }
  const descriptor = resolveTyped(typedName, catalog)
  if (descriptor === undefined) return undefined
  if (descriptor.hint !== undefined) {
    if (request.attachments > 0 && !request.acceptsAttachments(descriptor.name)) {
      throw validationError(attachmentsUnsupported(typedName))
    }
    // The claim's token keeps the spelling the draft carries (the typed name,
    // localized alias included); the submitted line always uses the catalogue
    // name (dsh `leadingClaim` with `token.slice(1)`).
    return leadingClaim(descriptor, typedName)
  }
  if (!bare) return undefined
  if (request.attachments > 0) throw validationError(attachmentsUnsupported(typedName))
  return { kind: 'execute', line: `/${descriptor.name}` }
}

/**
 * Resolve typed spelling against the catalogue (dsh `resolveCommand`): an
 * exact name wins, then the localized token aliases select their built-in, so
 * a line written `/计划 x` reaches the `plan` descriptor.
 */
function resolveTyped(token: string, catalog: readonly HostDescriptor[]): HostDescriptor | undefined {
  const exact = findHost(catalog, token)
  if (exact !== undefined) return exact
  const alias = Object.entries(BUILTIN_FACES).find(([, face]) => face.token === token)
  return alias === undefined ? undefined : findHost(catalog, alias[0])
}
