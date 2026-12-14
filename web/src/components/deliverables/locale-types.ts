import { deliverablesT } from '../conversation-locale.ts'

/** Namespace-bound translator matching the ported dsh view props. */
export interface PropsLocale {
  readonly t: typeof deliverablesT
}

export type { ConversationValues } from '../conversation-locale.ts'
