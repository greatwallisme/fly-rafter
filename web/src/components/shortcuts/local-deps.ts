import { unavailableError } from '../../api/errors.ts'
/** Local mirrors of the two dependency-free dsh utility primitives. */
export type Branded<K extends string> = string & { readonly __brand?: K }
export const randomUUID = (): string => crypto.randomUUID()
export function assertNever(_value: never, _label: string): never {
  throw unavailableError(`${_label}: unreachable`)
}
