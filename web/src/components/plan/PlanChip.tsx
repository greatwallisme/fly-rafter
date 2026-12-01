/** The plan chip's exit face over the interaction API (the dsh `exitPlanMode`:
 * execute `/plan off`; a refused execution returns the failure line, an
 * unmatched command reports the unknown-command line, success answers null —
 * the fr adapter projects a matched execution to `{commandId, result}`, so the
 * null answer is the unmatched arm). */

import { ApiError, type InteractionApi } from '../../api/index.ts'

export function exitPlanModeFace(
  interactions: InteractionApi,
  sessionId: string,
): () => Promise<string | null> {
  return async (): Promise<string | null> => {
    try {
      const result = await interactions.commandsExecute({
        agentId: sessionId,
        line: '/plan off',
        submittedAttachments: [],
      })
      if (result === null || result === undefined) return 'unknown command: /plan off'
      return null
    } catch (error) {
      if (error instanceof ApiError) return `${error.message} (${error.code})`
      return error instanceof Error ? error.message : String(error)
    }
  }
}
