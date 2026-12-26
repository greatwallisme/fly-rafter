/** Fixed zh copy for the conversation timeline node renderers (LEDGER E/G).
 *
 * The strings are lifted verbatim from the dsh `ui-chat` locale source of truth
 * (`packages/client/ui-chat/src/client/locale.ts`, the `zh` dictionary): the
 * timeline renders the same labels dsh's own zh build shows, so a fr vs dsh
 * screenshot diff is a layout/behaviour diff, never a translation diff. Only
 * labels this timeline actually renders are carried here.
 */

/** The zh timeline copy (the dsh `zh` dictionary subset). */
export const CHAT_LABELS = {
  // ReasoningRow
  think: '思考',
  // Turn process disclosure
  stopped: '已停止',
  turnProcessWorked: '已完成',
  turnProcessTook: '已完成，用时 ',
  turnProcessFailed: '处理失败',
  // Turn tail / assistant actions
  copy: '复制',
  branch: '在新对话中分支',
  branchUnavailable: '仅可从已完成轮次的最后一条消息分支',
  // Turn error and max tokens
  taskStopped: '任务已停止',
  turnError: '本轮运行失败',
  maxTokens: '已达到输出 token 上限',
  maxTokensHint: '回答被截断，已有输出保留在对话中。发送“继续”可让模型接着输出。',
  // Model retry
  retryActive: '正在重试模型请求',
  retryCancelled: '模型请求重试已取消',
  retryStarted: '已重试模型请求',
  retryScheduled: '等待重试模型请求',
  retryDelay: '重试延迟：',
  retryFailure: '失败原因：',
  // Failure codes
  failureAuth: 'API 密钥无效',
  failureAccountSignedOut: '任务已因退出 DeepSeek 登录而停止。',
  failureInterrupted: 'DSH 进程在本轮完成前退出（例如被强制结束、崩溃或关闭超时），重新启动后本轮已中止。未完成的工具调用结果未知。',
  failureAccountSignInRequired: '请先登录 DeepSeek，并确认请求地址支持账号认证。',
  failureQuota: '当前请求的额度已用尽',
  // System prompt
  systemPrompt: '系统提示词',
  systemPromptUpdate: '系统提示词更新',
  // Context injection / recall
  contextInjection: '上下文注入',
  contextRecall: '跨会话召回',
  toolsUpdated: '工具已更新',
  toolAdded: '已添加工具：{name}',
  toolRemoved: '已移除工具：{name}',
  toolsAdded: '新增：{names}',
  toolsRemoved: '移除：{names}',
  toolsAddedCount: '新增 {count} 个',
  toolsRemovedCount: '移除 {count} 个',
  toolsChanged: '新增 {added} 个，移除 {removed} 个',
  // Compaction
  compaction: '上下文已压缩',
  compactionCompleted: '已压缩 {items} 条历史记录（约 {tokens} tokens）',
  compactionExpand: '点击查看压缩摘要',
  compactionUnavailable: '压缩摘要不可用',
  compactionCommandTitle: 'compact',
  // Turn trigger
  triggerExplanation: '这条通知触发了本轮回复。',
  triggerRequest: '收到执行请求',
  triggerGoal: '继续执行目标',
  triggerAgent: '收到任务消息',
  triggerTeam: '收到团队消息',
  triggerSubagent: '子任务状态更新',
  triggerGithub: '收到 GitHub 事件',
  triggerWebhook: '收到外部事件',
  triggerSchedule: '自动化任务',
  triggerJob: '后台任务状态更新',
  triggerPlugin: '插件状态更新',
  // Unknown surface
  unknownSurface: '未知 surface 事件：{type}',
  unknownBlock: '未知内容块',
  jsonTruncated: '… 已截断，共 {total} 字符',
  // Usage / stats
  usageConsumed: '用量 {total}',
  usageTitle: '本轮用量',
  usageModel: '提供方 / 模型',
  usageCacheHit: '缓存命中',
  usageInput: '未缓存输入',
  usageCacheRead: '缓存读取',
  usageCacheWrite: '缓存写入',
  usageOutput: '输出',
  usageReasoning: '（其中推理 {tokens}）',
  usageCount: '{count} tok',
  // Duration / counts
  secondUnit: '秒',
  minuteUnit: '分',
  hourUnit: '小时',
  groupSeparator: ',',
  // Running status (whale tail)
  running: '运行中',
  // Load-earlier seat (dsh `chat.loadOlder` ui-chat locale zh; the pending
  // caption is dsh's shared `loading` zh key)
  loadOlder: '加载更早',
  loading: '加载中',
} as const

/** Fill `{name}` tokens in one label (the dsh locale interpolation). */
export function label(template: string, params?: Readonly<Record<string, string | number>>): string {
  if (params === undefined) return template
  return template.replace(/\{(\w+)\}/g, (match, key: string) =>
    key in params ? String(params[key]) : match)
}
