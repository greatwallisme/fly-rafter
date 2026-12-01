/** `approval` namespace dictionary (the dsh `ui-approval/src/client/locales.ts`
 * zh arm, verbatim) plus the structural contract the panel reads. */

/** Chinese dictionary (the dsh zh arm, verbatim; the key-set source of truth). */
export const approvalZh = {
  waiting: '等待审批',
  'detail.aria': '审批详情',
  escalation: '工具 {toolName} 请求越权执行',
  reject: '拒绝',
  allowOnce: '允许一次',
} as const

/** The approval dictionary key union. */
export type ApprovalKey = keyof typeof approvalZh

/** One answerable approval presentation (the dsh `PendingApproval` shape over
 * fr's store-driven card). */
export interface PendingApproval {
  /** Render identity (the delivery's event id). */
  readonly key: string
  /** Tool requesting the decision. */
  readonly toolName: string
  /** Optional correlated Tool call. */
  readonly callId: string | undefined
  /** Human-readable reason supplied by the requester. */
  readonly reason: string | undefined
  /** Localized presentation copy; the audit reason remains unchanged. */
  readonly displayReason: Readonly<Record<string, string>> | undefined
  /** Whether this request can still accept a decision. */
  readonly answerable: boolean
  /** Resolve the waterfall with the user's decision. */
  readonly answer: (outcome: ApprovalDecision) => Promise<void>
}

/** Decisions this interactive Client presentation returns. */
export type ApprovalDecision = 'allowed-once' | 'rejected'

/** The bound translator over the approval dictionary. */
export type ApprovalTranslate = (key: ApprovalKey, params?: Readonly<Record<string, string>>) => string

/** Bind one dictionary lookup (the dsh `t` seat). */
export function approvalT(key: ApprovalKey, params?: Readonly<Record<string, string>>): string {
  const text: string = approvalZh[key]
  if (params === undefined) return text
  return text.replace(/\{(\w+)\}/gu, (whole, name: string) => params[name] ?? whole)
}

/** Read one display reason in the active UI language (the dsh
 * `resolveReason`: zh preferred, English fallback). */
export function resolveApprovalReason(reason: Readonly<Record<string, string>>): string {
  return reason.zh ?? reason.en ?? Object.values(reason)[0] ?? ''
}