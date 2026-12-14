import { changesReviewAddress } from './changes.ts'

export const CHANGES_REVIEW_KIND = 'changes-review'

/** Keep initial file choice with the tab, so reopening it does not silently reset another review. */
export function changesReviewTab(sessionId: string, seq: number, turn: number, index: number): { kind: string; contentId: string; title: string; initialIndex: number } {
  return { kind: CHANGES_REVIEW_KIND, contentId: `${changesReviewAddress({ sessionId, seq, turn })}?index=${String(index)}`, title: `第 ${String(turn)} 轮改动`, initialIndex: index }
}
