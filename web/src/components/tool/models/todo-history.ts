import type { SessionEventLike } from '../../../api/stream.ts'
import type { TodoBaseline, TodoHistory } from '../../ui-primitives/dsh-deps.ts'
import type { TodoItem } from '../../TodoPanel.tsx'

function dataOf(event: SessionEventLike): Record<string, unknown> {
  const data = event.data
  return typeof data === 'object' && data !== null ? data as Record<string, unknown> : {}
}

function scalarOf(data: Record<string, unknown>, key: string): string | undefined {
  return typeof data[key] === 'string' ? data[key] : undefined
}

function isCall(event: SessionEventLike): boolean {
  if (event.type === 'tool/call') return true
  return event.type === 'tool/ptc-dispatch-start' || event.type === 'tool/ptc-dispatch'
}

/**
 * Replays durable `todo/write` snapshots independently of tool success. Every
 * root or nested todo call retains the list immediately preceding its start,
 * including when history is loaded before earlier pages are prepended.
 */
export function todoHistoryOf(events: readonly SessionEventLike[]): TodoHistory {
  const calls = new Map<string, TodoBaseline>()
  let previous: readonly TodoItem[] | undefined
  for (const event of events) {
    const data = dataOf(event)
    if (event.type === 'todo/write' && Array.isArray(data.todos)) {
      previous = data.todos as readonly TodoItem[]
      continue
    }
    if (!isCall(event) || scalarOf(data, 'name') !== 'todo_write') continue
    const callId = scalarOf(data, 'callId') ?? scalarOf(data, 'subCallId')
    if (callId !== undefined && !calls.has(callId)) calls.set(callId, { todos: previous })
  }
  return { get: callId => calls.get(callId) }
}
