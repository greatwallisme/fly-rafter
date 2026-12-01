import { useMemo } from 'react'
import { IconChecklistOutlineRegular } from '../../ui-primitives/index.ts'
import type { PropsLocale } from '../../ui-primitives/dsh-deps.ts'
import type { ToolCallViewProps } from '../../ui-primitives/dsh-deps.ts'
import { todoDiffModel } from '../models/todo-diff-model.ts'
import { toolRowModel } from '../models/tool-call-model.ts'
import { ToolRow } from '../components/ToolRow.tsx'
import { planSummary, type PlanItemLike } from './plan-summary.ts'

type TodoRowProps = ToolCallViewProps & PropsLocale<'conversation'>

function isItem(value: unknown): value is PlanItemLike {
  return typeof value === 'object' && value !== null
}

/**
 * The row's summary split at the ellipsis boundary: `text` truncates, `extra`
 * is the parallel-active count that must not, so a narrow row never clips the
 * one part that says several tasks are running.
 */
interface RowSummary {
  text: string
  extra: number
}

function summarize(argsRaw: string | null, t: TodoRowProps['t']): RowSummary | null {
  if (argsRaw === null) return null
  let parsed: unknown
  try {
    parsed = JSON.parse(argsRaw)
  } catch {
    // Mid-stream truncation or malformed model JSON: fall back to the generic summary.
    return null
  }
  // Valid JSON with invalid todo fields (null root, non-array todos, null items —
  // a rejected tool/call retains such args verbatim): same generic fallback.
  if (typeof parsed !== 'object' || parsed === null) return null
  const todos = (parsed as { todos?: unknown }).todos
  if (!Array.isArray(todos) || !todos.every(isItem)) return null
  const { done, total, activeContent, activeExtra } = planSummary(todos)
  const head = t('todo.completed', { done, total })
  return {
    text: activeContent === null ? head : `${head} · ${activeContent}`,
    extra: activeExtra,
  }
}

/** Summarizes a plan update without presenting a cancelled call as completed. */
export function TodoRow({ toolName, block, inspect, useDisclosure, useTodoHistory, useSession, t }: TodoRowProps) {
  // The task-history and session seats are optional runtime props: fr supplies
  // them from its flat timeline, and callers without them get the honest
  // no-predecessor rendering (the diff reads "unavailable", never a fake).
  const baseline = useTodoHistory === undefined ? undefined : useTodoHistory(history => history?.get(block.callId))
  const hasMore = useSession === undefined ? false : useSession(snapshot => snapshot.hasMore)
  const diff = useMemo(() => todoDiffModel(block, baseline, hasMore, t), [block, baseline, hasMore, t])
  const model = toolRowModel(toolName, block)
  const summary = summarize(model.bodyRaw, t) ?? { text: model.summary, extra: 0 }
  return (
    <ToolRow
      useDisclosure={useDisclosure}
      t={t}
      variant={model.variant}
      toolName={toolName}
      icon={<IconChecklistOutlineRegular />}
      title={t(model.titleKey)}
      summary={summary.text}
      summarySuffix={[diff?.summary, summary.extra > 0 ? `+${summary.extra}` : null]
        .filter((part): part is string => part !== null && part !== undefined).join(' · ') || null}
      bodyRaw={model.bodyRaw}
      output={model.output}
      details={diff?.details}
      errorSummary={model.errorSummary}
      state={model.state}
      inspect={inspect}
    />
  )
}

