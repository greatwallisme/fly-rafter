/** The chat namespace dictionary entries the session-stat pills and the
 * context meter render (the dsh `ui-chat/locale.ts` + `ui-conversation/
 * locales.ts` zh arms, verbatim subset). */

export const statsZh = {
  'number.thousand': '{value}K',
  'number.million': '{value}M',
  'number.groupSeparator': ',',
  'duration.compactSeconds': '{seconds}秒',
  'duration.compactMinutes': '{minutes}分{seconds}秒',
  'stats.counts': '{turns} 轮 {steps} 步',
  'stats.cacheHit': '缓存命中 {percent}%',
  'stats.dialog.title': '会话统计',
  'stats.dialog.usageTitle': 'Token 用量',
  'stats.dialog.llmTime': '模型用时',
  'stats.dialog.toolTime': '工具调用用时',
  'stats.dialog.ttft': '首 token 平均（TTFT）',
  'stats.dialog.speed': '输出速度（TPS）',
  'message.tokensPerSecond': '{tps} tok/s',
  'message.turnUsage.count': '{count} tok',
  'message.turnUsage.cacheHit': '缓存命中',
  'message.turnUsage.input': '未缓存输入',
  'message.turnUsage.cacheRead': '缓存读取',
  'message.turnUsage.cacheWrite': '缓存写入',
  'message.turnUsage.output': '输出',
  'context.aria': '上下文已用 {percent}',
  'context.used': '上下文已用',
  'context.system': '系统提示词',
  'context.tools': '工具定义',
  'context.messages': '对话消息',
} as const

export type StatsKey = keyof typeof statsZh

const interpolate = (text: string, params?: Readonly<Record<string, string | number>>): string =>
  params === undefined
    ? text
    : text.replace(/\{(\w+)\}/gu, (whole, name: string) => String(params[name] ?? whole))

/** Bind one stats dictionary lookup (the dsh `t` seat). */
export function statsT(key: string, params?: Readonly<Record<string, string | number>>): string {
  return interpolate(statsZh[key as StatsKey] ?? key, params)
}