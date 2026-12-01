/** The argument view a tool block carries (the dsh `PartialArguments` subset the
 * cards read). fr receives complete argument JSON on the `tool/call` event, so
 * this is an eager parse rather than dsh's streaming scanner: every reader is
 * total and answers `undefined`/`false` for an absent or mistyped field. */

export interface ArgLengthOptions {
  readonly step?: number
  readonly offset?: number
}

/** Lazy readers over one tool call's parsed arguments. */
export interface ToolArgs {
  complete(key: string): boolean
  has(key: string): boolean
  text(key: string): string | undefined
  stringLength(key: string, options?: ArgLengthOptions): number | undefined
}

/** One argument view over a parsed JSON object. */
class ObjectArgs implements ToolArgs {
  constructor(private readonly value: Readonly<Record<string, unknown>>) {}

  has(key: string): boolean {
    return Object.hasOwn(this.value, key)
  }

  complete(key: string): boolean {
    return Object.hasOwn(this.value, key)
  }

  text(key: string): string | undefined {
    const value = this.value[key]
    return typeof value === 'string' ? value : undefined
  }

  stringLength(key: string, options?: ArgLengthOptions): number | undefined {
    const text = this.text(key)
    if (text === undefined) return undefined
    const step = options?.step ?? 1
    const offset = options?.offset ?? 0
    if (step <= 1) return text.length
    // A stepped read reports the rounded-up total only: a change registers when
    // the next step boundary is crossed, never per character.
    return offset + Math.ceil((text.length - offset) / step) * step
  }
}

/** The view of a call whose arguments are an already-parsed object. */
export function argsFromObject(value: unknown): ToolArgs {
  return new ObjectArgs(typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as Readonly<Record<string, unknown>>
    : {})
}

/** The view of a call whose arguments are the complete JSON text. */
export function argsFromText(text: string): ToolArgs {
  try {
    return argsFromObject(JSON.parse(text))
  } catch {
    // A rejected or non-JSON call keeps its raw text: no field is addressable.
    return argsFromObject({})
  }
}

/** The view of a call with no arguments available. */
export const EMPTY_ARGS: ToolArgs = argsFromObject({})
