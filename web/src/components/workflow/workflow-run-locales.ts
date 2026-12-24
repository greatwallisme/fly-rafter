/** `workflowRun` namespace dictionary (dsh
 * `ui-workflow-run/src/client/locales.ts` zh keys, fr local form). */

/** Simplified Chinese dictionary (the key-set source of truth). */
export const workflowRunZh = {
  'run.title': '{name}',
  'run.members.one': '{count} 个成员',
  'run.members.other': '{count} 个成员',
  'run.empty': '没有启动成员',
  'phase.unassigned': '未分阶段',
  'phase.empty': '空阶段名',
  'statusCount.running': '运行中 {count}',
  'statusCount.completed': '已完成 {count}',
  'statusCount.failed': '失败 {count}',
  'statusCount.cancelled': '已取消 {count}',
  'statusCount.interrupted': '已中断 {count}',
  'member.empty': '空成员名',
  'member.open': '打开 {name}',
  'status.running': '运行中',
  'status.completed': '已完成',
  'status.failed': '失败',
  'status.cancelled': '已取消',
  'status.interrupted': '已中断',
} as const

/** Union of this namespace's dictionary keys. */
export type WorkflowRunKey = keyof typeof workflowRunZh

/** Interpolation parameters for one workflow-run label. */
export type WorkflowRunParams = Readonly<Record<string, string | number>>

/** Translate one workflow-run key, substituting `{name}` placeholders. */
export type WorkflowRunTranslate = (key: WorkflowRunKey, params?: WorkflowRunParams) => string

/** Format one workflow-run label with its `{placeholder}` parameters. */
export function workflowRunTranslate(key: WorkflowRunKey, params?: WorkflowRunParams): string {
  const template: string = workflowRunZh[key]
  if (params === undefined) return template
  return template.replace(/\{(\w+)\}/gu, (_match, name: string) => {
    const value = params[name]
    return value === undefined ? `{${name}}` : String(value)
  })
}
