/** fr's tool-card dispatch table: wire tool name -> the ported keyed row. A name
 * absent here renders {@link GenericToolCard}. The lists mirror dsh's registrant
 * plugins; each row keeps its dsh source, only the table is fr's. */

import type { ImageAttachmentRef, MessageImageLoader, UseDisclosure } from './../ui-primitives/dsh-deps.ts'
import { useState, type ReactNode } from 'react'
import { GenericToolCard } from './toolviews/GenericToolCard.tsx'
import { BashRow } from './toolviews/bash-sample.tsx'
import { FileMutationRow } from './toolviews/file-mutation-row.tsx'
import { ReadRow } from './toolviews/read-row.tsx'
import { ReadImageRow } from './toolviews/read-image-row.tsx'
import { SearchRow } from './toolviews/search-row.tsx'
import { WebRow } from './toolviews/web-row.tsx'
import { TodoRow } from './toolviews/todo-row.tsx'
import { AskQuestionRow } from './toolviews/ask-question-row.tsx'
import { DetailsRow } from './toolviews/details-row.tsx'
import { PresentRow } from './toolviews/present-row.tsx'
import { SkillRow } from './toolviews/skill-row.tsx'

// eslint-disable-next-line @typescript-eslint/no-explicit-any
/** The row component signature every toolview shares. The dispatch table holds
 * heterogeneous rows (some declare child slots), so this is intentionally loose;
 * each row narrows the props it actually reads. */
export type ToolRowComponent = (props: any) => ReactNode

/** Recorded-result / control tools presented by the shared details row. */
const DETAILS_KEYS = [
  'create_goal', 'get_goal', 'update_goal', 'schedule_create', 'schedule_list', 'schedule_delete',
  'schedule_update', 'cordis_inspect_list', 'cordis_inspect_query', 'cordis_inspect_self', 'workflow',
  'ralph', 'session_event_read', 'session_event_search', 'session_event_trace', 'session_search',
  'session_trace', 'list_subagent_models', 'subagent', 'list_agents', 'send_message', 'interrupt_agent',
  'job_list', 'job_output', 'job_kill', 'terminal_open', 'terminal_read', 'terminal_list',
  'terminal_signal', 'terminal_close', 'lsp', 'spawn_teammate', 'team_task_create', 'team_task_get',
  'team_task_update', 'team_task_list', 'wait_agent',
]

/** Wire tool name -> its keyed row. */
const TOOL_ROWS: ReadonlyMap<string, ToolRowComponent> = new Map<string, ToolRowComponent>([
  ['bash', BashRow], ['pwsh', BashRow],
  ['edit', FileMutationRow], ['write', FileMutationRow],
  ['read', ReadRow], ['read_image', ReadImageRow],
  ['web_search', WebRow], ['web_fetch', WebRow],
  ['grep', SearchRow], ['glob', SearchRow],
  ['todo_write', TodoRow], ['ask_user_question', AskQuestionRow],
  ['present', PresentRow], ['skill', SkillRow],
  ...DETAILS_KEYS.map((key): [string, ToolRowComponent] => [key, DetailsRow]),
])

/** Resolve the keyed row for a wire tool name (generic card when none). */
export function toolRowFor(toolName: string): ToolRowComponent {
  return TOOL_ROWS.get(toolName) ?? GenericToolCard
}

/** Whether a tool name has a dedicated row (else the generic card renders it). */
export function hasToolRow(toolName: string): boolean {
  return TOOL_ROWS.has(toolName)
}

/** The per-call disclosure factory (dsh `useDisclosure`): each invocation in a
 * distinct row instance owns independent open state, so a list of rows each
 * toggle independently. */
export const useToolDisclosure: UseDisclosure = () => {
  const [expanded, setExpanded] = useState(false)
  return {
    expanded,
    setExpanded,
    toggle: () => { setExpanded((value) => !value) },
  }
}

/** Wrap a synchronous attachment resolver as the loader the rows expect. */
export function messageImageLoader(resolve: (attachment: ImageAttachmentRef) => string | undefined): MessageImageLoader {
  const loader = async (attachment: ImageAttachmentRef): Promise<string> => resolve(attachment) ?? ''
  return Object.assign(loader, { peek: resolve })
}
