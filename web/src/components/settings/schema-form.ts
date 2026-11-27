/** JSON Schema traversal for settings fields (W6-d).
 *
 * dsh reads its settings fields from schemastery's internal node shape
 * (`{type:'object'|'dict'|'union', dict|inner|list}`). fr's rail projects to
 * JSON Schema 2020-12 (`fr-schema::to_json_schema`), whose value positions are
 * wrapped as `{...annotations, anyOf: [<core>, {$ref: '#/$defs/loaderExpression'}]}`.
 * This module is the fr-side equivalent of dsh `ui-settings/src/client/schema.ts`
 * `nodeAtPath`/`getPath`: it resolves a field node to the one branch a form can
 * render and reads the constraint keywords the controls need.
 */

/** One resolved field node. */
export interface FieldNode {
  /** The field's key inside its section. */
  readonly name: string
  /** `string` | `integer` | `number` | `boolean` | `object` | `array` | `null`
   * (null = unconstrained `Any`). */
  readonly type: string | null
  /** Choice list for a string/integer enum. */
  readonly choices: readonly string[] | null
  readonly minimum: number | null
  readonly maximum: number | null
  readonly required: boolean
  readonly description: string | null
  readonly defaultValue: unknown
}

/** Unwraps the loader-expression wrapper: a value position is
 * `{anyOf: [core, loaderExpression]}`; the core branch is the real node. */
function coreBranch(node: unknown): Record<string, unknown> | null {
  if (typeof node !== 'object' || node === null || Array.isArray(node)) return null
  const record = node as Record<string, unknown>
  const branches = record.anyOf
  if (!Array.isArray(branches)) return record
  for (const branch of branches) {
    if (typeof branch !== 'object' || branch === null) continue
    const candidate = branch as Record<string, unknown>
    // The expression alternative is the `$ref` node; the core branch carries
    // the real `type`/`enum`/bounds.
    if (candidate.$ref !== undefined) continue
    if (candidate.anyOf !== undefined) {
      const inner = coreBranch(candidate)
      if (inner !== null) return inner
      continue
    }
    return candidate
  }
  return record
}

/** Reads one declared type, preferring the first non-`null` entry of a union
 * type list (`type: ['string','null']`). */
function typeOf(node: Record<string, unknown>): string | null {
  const declared = node.type
  if (typeof declared === 'string') return declared === 'null' ? null : declared
  if (Array.isArray(declared)) {
    for (const entry of declared) {
      if (typeof entry === 'string' && entry !== 'null') return entry
    }
    return null
  }
  return null
}

/** Reads an enum list (strings only: fr's rail enum members are strings). */
function choicesOf(node: Record<string, unknown>): readonly string[] | null {
  const values = node.enum
  if (!Array.isArray(values)) return null
  const choices = values.filter((value): value is string => typeof value === 'string')
  return choices.length === 0 ? null : choices
}

/** Reads a numeric bound. */
function boundOf(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null
}

/** Reads one property's node. */
function propertyNode(node: Record<string, unknown>, name: string): Record<string, unknown> | null {
  const properties = node.properties
  if (typeof properties !== 'object' || properties === null || Array.isArray(properties)) return null
  return coreBranch((properties as Record<string, unknown>)[name])
}

/** Resolves one field of a section schema; null when the schema does not
 * declare it (the form then refuses to render a fabricated control). */
export function fieldNodeOf(schema: unknown, name: string): FieldNode | null {
  const root = coreBranch(schema)
  if (root === null) return null
  const node = propertyNode(root, name)
  if (node === null) return null
  const requiredNames = Array.isArray(root.required) ? root.required : []
  return {
    name,
    type: typeOf(node),
    choices: choicesOf(node),
    minimum: boundOf(node.minimum),
    maximum: boundOf(node.maximum),
    required: requiredNames.includes(name),
    description: typeof node.description === 'string' ? node.description : null,
    defaultValue: node.default ?? null,
  }
}

/** Every declared top-level field of a section schema, in declaration order
 * (the order the host's JSON encoder preserved). */
export function declaredFieldsOf(schema: unknown): readonly string[] {
  const root = coreBranch(schema)
  if (root === null) return []
  const properties = root.properties
  if (typeof properties !== 'object' || properties === null || Array.isArray(properties)) return []
  return Object.keys(properties)
}

/** Reads a nested value by a string-key or array-index path (the dsh
 * `getPath`). */
export function getPath(value: unknown, path: readonly string[]): unknown {
  let current: unknown = value
  for (const key of path) {
    if (Array.isArray(current)) {
      current = current[Number(key)]
      continue
    }
    if (typeof current !== 'object' || current === null) return undefined
    current = (current as Record<string, unknown>)[key]
  }
  return current
}

/** The protocol identifiers a route profile declares, read from the route
 * dict's `api` enum (the dsh `protocolChoices`, JSON-Schema form). */
export function protocolChoices(schema: unknown): readonly string[] {
  const root = coreBranch(schema)
  if (root === null) return []
  const providers = propertyNode(root, 'providers')
  if (providers === null) return []
  // `providers` is a dict: its values carry the profile shape.
  const values = coreBranch(providers.additionalProperties)
  if (values === null) return []
  const api = propertyNode(values, 'api')
  if (api === null) return []
  return choicesOf(api) ?? []
}
