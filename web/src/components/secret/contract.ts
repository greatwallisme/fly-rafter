/** The user-text rule/node contract the secret mask reads (the dsh
 * `ui-conversation/contract/user-text.ts` subset: the registered business IDs,
 * the discriminated JSON node over an original-text range, and the forward
 * matcher). fr's own user-text render runs the secret rule directly over the
 * message text; there is no other registered rule, so the contract collapses to
 * what the secret scanner and its render produce. */

/** The registered business IDs plus the document-owned `text` ID. */
export type UserTextId = 'text' | 'secret'

/** Discriminated JSON node over a nonempty half-open UTF-16 range. */
export type UserTextNode<K extends UserTextId = UserTextId> = {
  [Id in K]: {
    readonly id: Id
    readonly start: number
    readonly end: number
    readonly data: Id extends 'secret'
      ? { readonly masked: string }
      : { readonly text: string; readonly display?: string }
  }
}[K]

/** One forward matcher for business references or text replacements. */
export interface UserTextRule<out Id extends string = string> {
  readonly id: Id
  /** Finite ascending priority; equal values use stable ID ordering. */
  readonly order: number
  /** Find one nearest candidate at or after `from`. */
  match(text: string, from: number): (UserTextNode & { readonly id: Id }) | UserTextNode<'text'> | undefined
}
