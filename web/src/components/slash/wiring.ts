/** Slash-surface wiring helpers the App composes (W6-b): the command
 * candidate source built over the cached catalogue plus the local
 * contributions, and the attachment-acceptance fact the Enter path consults.
 *
 * Keeping these here (rather than inside the App body) lets the vitest gate
 * exercise the wiring without a DOM: the source's `candidates` is one pure
 * composition over two inputs.
 */

import { composeCandidates, type Contribution } from './catalogue.ts'
import type { InputTriggerCandidate } from './menu.ts'
import type { CandidateSource } from './session.ts'
import type { TriggerHit } from './detect.ts'
import type { HostDescriptor } from './catalogue.ts'
import { BUILTIN_FACES } from './catalogue.ts'

/** The `/file` contribution's label (the file-reference and section copy the
 * reference menu owns; this one is the composer's add-file row). */
export const FILE_CONTRIBUTION_LABEL = '文件'

/** The `/file` row's description (dsh `locales.ts` `description.file`). */
export const FILE_CONTRIBUTION_DESCRIPTION = '附加文件或截图'

/** The client contributions for one session (W6-b): `/file` always, `/model`
 * only when the session is not an addressed read-only subagent (dsh's
 * `available: session => sessions.subagentAddress(session.sessionId) === undefined`).
 */
export function createContributionList(readOnly: boolean): readonly Contribution[] {
  return [
    {
      name: 'file',
      label: FILE_CONTRIBUTION_LABEL,
      description: FILE_CONTRIBUTION_DESCRIPTION,
      icon: 'file',
      available: !readOnly,
    },
    {
      name: 'model',
      label: MODEL_CONTRIBUTION_LABEL,
      description: MODEL_CONTRIBUTION_DESCRIPTION,
      available: !readOnly,
    },
    {
      name: 'side',
      label: SIDE_CONTRIBUTION_LABEL,
      description: SIDE_CONTRIBUTION_DESCRIPTION,
      available: !readOnly,
    },
  ]
}

/** The `/side` contribution's label (dsh `client-ui-sidechat` zh `command`). */
export const SIDE_CONTRIBUTION_LABEL = '侧边对话'

/** The `/side` row's description (dsh `command.description`). */
export const SIDE_CONTRIBUTION_DESCRIPTION = '从当前位置分支，在右侧栏继续'

/** The `/model` contribution's label (dsh `ui-model-selection` `command.label`). */
export const MODEL_CONTRIBUTION_LABEL = '模型'

/** The `/model` row's description (dsh `command.label` / `command.description`). */
export const MODEL_CONTRIBUTION_DESCRIPTION = '选择本会话使用的模型'

/** The built-in host commands whose definitions declare attachment support
 * (dsh `input.attachments` on the descriptor: `plan` and `goal`). */
const ATTACHMENT_ACCEPTING: readonly string[] = ['goal', 'plan']

/** Whether one host command accepts attachments (the Enter path's gate). */
export function acceptsAttachments(name: string): boolean {
  return ATTACHMENT_ACCEPTING.includes(name)
}

/** The built-in rows' localized labels (the menu's `label` field). */
export function localizedLabel(name: string): string | undefined {
  return BUILTIN_FACES[name]?.label
}

/** Resolve one category label (the popup's section title fallback; kept for
 * callers that need a stable string). */
export function resolvedCategoryLabel(name: string): string {
  return localizedLabel(name) ?? name
}

/** The command source's inputs. */
export interface CommandSourceOptions {
  /** The cached catalogue read (one fetch per session generation). */
  readonly catalog: (signal: AbortSignal) => Promise<readonly HostDescriptor[]>
  /** The live contributions (`available` recomputed per pass). */
  readonly contributions: () => readonly Contribution[]
}

/**
 * Build the `/` candidate source (dsh `CommandUiRuntime.candidates`).
 * @returns the menu source over the catalogue plus contributions.
 */
export function createCommandSource(options: CommandSourceOptions): CandidateSource {
  return {
    name: 'command',
    trigger: '/',
    async candidates(hit: TriggerHit, _drilled: boolean, signal: AbortSignal): Promise<readonly InputTriggerCandidate[]> {
      const catalog = await options.catalog(signal)
      if (signal.aborted) return []
      return composeCandidates(catalog, options.contributions(), hit.query, hit.position)
    },
  }
}
