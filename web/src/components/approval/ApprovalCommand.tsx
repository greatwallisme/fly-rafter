/** Chat-owned approval detail resolving a correlated Tool call's command (the
 * dsh `ui-chat/src/client/chat/ApprovalCommand.tsx` port).
 *
 * The dsh version selects from the Chat snapshot node map; fr reads the same
 * information from its flat timeline (`deriveTimeline` tool rows). A command
 * whose correlated call is absent, malformed, or carries no `command` renders
 * nothing — never a fabricated command line. */

import type { SessionEventLike } from '../../api/stream.ts'

/** The parsed args of a tool call, when the raw argument string decodes. */
function argsOf(raw: string | undefined): Record<string, unknown> | undefined {
  if (raw === undefined || raw === '') return undefined
  try {
    const value: unknown = JSON.parse(raw)
    return typeof value === 'object' && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : undefined
  } catch {
    return undefined
  }
}

/** Extract a shell command from a correlated Tool call when its arguments carry one. */
export function commandOf(raw: string | undefined): string | undefined {
  const args = argsOf(raw)
  return args !== undefined && typeof args.command === 'string' ? args.command : undefined
}

/** Find the command of the tool call correlated with an approval. The events
 * are the session's durable log; the call lands as `tool/call` (root) or
 * `tool/ptc-dispatch*` (a child PTC call), whose `arguments` is a string or a
 * decoded JSON object. */
export function commandForCall(
  events: readonly SessionEventLike[],
  callId: string,
): string | undefined {
  for (const event of events) {
    const type = event.type
    if (type !== 'tool/call' && !type.startsWith('tool/ptc-dispatch')) continue
    const data = event.data as Record<string, unknown> | undefined
    if (data === undefined) continue
    const candidate = data.callId ?? data.parentCallId ?? data.id
    if (candidate !== callId) continue
    const raw = data.arguments
    const command = typeof raw === 'string'
      ? commandOf(raw)
      : raw === undefined ? undefined : commandOf(JSON.stringify(raw))
    if (command !== undefined) return command
  }
  return undefined
}

/** Render the command of the tool call correlated with an approval. */
export function ApprovalCommand({ command }: { readonly command: string | undefined }): JSX.Element | null {
  return command === undefined ? null : <>{command}</>
}