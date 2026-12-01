/** The branded-id helper (dsh `@deepseek-ai/dsh-brand` verbatim: a string
 * carrying a compile-time brand so a pane id never stands in for a tab id or a
 * bare string). */
const BRAND: unique symbol = Symbol('brand')

/** A string tagged with a phantom `B` discriminant. */
export type Branded<B extends string> = string & { readonly [BRAND]: B }
