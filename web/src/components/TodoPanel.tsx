import { unavailableError } from '../api/errors.ts'
import { useState } from 'react'
import {
  IconChecklistOutlineRegular, IconChevronDownOutlineRegular, IconChevronUpOutlineRegular, StateDot,
  type StateDotState,
} from './ui-primitives/index.ts'
import { conversationT } from './conversation-locale.ts'
import css from './TodoPanel.module.css'

export interface TodoItem {
  readonly content: string
  readonly status: 'completed' | 'in_progress' | 'pending'
}

export interface TodoPanelProps {
  /** The session's current plan (empty renders nothing). */
  readonly todos: readonly TodoItem[]
  readonly t: typeof conversationT
}

function assertNever(value: never): never {
  throw unavailableError(`unreachable todo status: ${String(value)}`)
}

function statusDotState(status: TodoItem['status']): StateDotState {
  switch (status) {
    case 'completed': return 'done'
    case 'in_progress': return 'ongoing'
    case 'pending': return 'idle'
    default: return assertNever(status)
  }
}

function statusLabel(status: TodoItem['status'], t: TodoPanelProps['t']): string {
  switch (status) {
    case 'completed': return t('todo.status.completed')
    case 'in_progress': return t('todo.status.inProgress')
    case 'pending': return t('todo.status.pending')
    default: return assertNever(status)
  }
}

function progressLabel(todos: readonly TodoItem[], t: TodoPanelProps['t']): string {
  const done = todos.filter(item => item.status === 'completed').length
  const active = todos.filter(item => item.status === 'in_progress').length
  const pending = todos.length - done - active
  return [
    ...done > 0 ? [t('todo.progress.done', { done })] : [],
    ...active > 0 ? [t('todo.progress.active', { active })] : [],
    ...pending > 0 ? [t('todo.progress.pending', { pending })] : [],
  ].join('\u2002·\u2002')
}

export function TodoPanel({ todos, t }: TodoPanelProps) {
  const [collapsed, setCollapsed] = useState(true)
  if (todos.length === 0) return null

  return (
    <section className={css.root} data-testid="todo-panel" aria-label={t('todo.title')}>
      <div className={css.body}>
        <button type="button" className={css.header} aria-expanded={!collapsed} onClick={() => { setCollapsed(value => !value) }}>
          <span className={css.lead} aria-hidden><IconChecklistOutlineRegular /></span>
          <span className={css.title}>{t('todo.title')}</span>
          <span className={css.progress}>{progressLabel(todos, t)}</span>
          <span className={css.chevron} aria-hidden>{collapsed ? <IconChevronUpOutlineRegular /> : <IconChevronDownOutlineRegular />}</span>
        </button>
        {!collapsed && <ul className={css.list}>
          {todos.map(item => <li key={item.content} className={css.item} data-status={item.status} title={item.content}>
            <span className={css.glyph} role="img" aria-label={statusLabel(item.status, t)}><StateDot state={statusDotState(item.status)} /></span>
            <span className={css.content}>{item.content}</span>
          </li>)}
        </ul>}
      </div>
    </section>
  )
}
