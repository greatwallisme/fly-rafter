import { expect, test } from 'vitest'
import type { SessionEventLike } from '../../src/api/stream.ts'
import { todoHistoryOf } from '../../src/components/tool/models/todo-history.ts'

function event(seq: number, type: string, data: Record<string, unknown>): SessionEventLike {
  return { seq, time: seq, type, data }
}

const first = [{ content: 'Inspect the reference', status: 'in_progress' }]
const second = [{ content: 'Inspect the reference', status: 'completed' }]

test('todo history sequences predecessor snapshots for root and nested calls', () => {
  const history = todoHistoryOf([
    event(1, 'tool/call', { name: 'todo_write', callId: 'initial' }),
    event(2, 'todo/write', { todos: first }),
    event(3, 'tool/call', { name: 'todo_write', callId: 'root' }),
    event(4, 'todo/write', { todos: second }),
    event(5, 'tool/ptc-dispatch-start', { name: 'todo_write', subCallId: 'nested' }),
    event(6, 'tool/call', { name: 'read', callId: 'unrelated' }),
  ])
  expect(history.get('initial')).toEqual({ todos: undefined })
  expect(history.get('root')).toEqual({ todos: first })
  expect(history.get('nested')).toEqual({ todos: second })
  expect(history.get('unrelated')).toBeUndefined()
})

test('prepending an older page retains its predecessor snapshot', () => {
  const later = [event(3, 'todo/write', { todos: first }), event(4, 'tool/call', { name: 'todo_write', callId: 'later' })]
  const previous = [event(1, 'tool/call', { name: 'todo_write', callId: 'earlier' }), event(2, 'todo/write', { todos: second })]
  expect(todoHistoryOf([...previous, ...later]).get('later')).toEqual({ todos: first })
  expect(todoHistoryOf([...previous, ...later]).get('earlier')).toEqual({ todos: undefined })
})
