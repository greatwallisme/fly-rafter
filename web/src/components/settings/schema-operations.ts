/** Plain JSON-schema and immutable path operations shared by the dsh Models
 * components. fr projects JSON Schema rather than schemastery nodes. */
import type { SettingsNamespaceView } from '../../api/settings.ts'

export interface LlmNativeAuth {
  readonly env: readonly string[]
  readonly oauth?: boolean
}

export interface SchemaNode {
  readonly meta?: { readonly default?: unknown }
  readonly properties?: Record<string, unknown>
  readonly additionalProperties?: unknown
  readonly items?: unknown
  readonly anyOf?: readonly unknown[]
  readonly type?: string
  readonly enum?: readonly string[]
  readonly default?: unknown
}

export interface SettingsSchemaOperations {
  rehydrate(serialized: unknown): unknown
  validate(schema: unknown, draft: unknown): string | undefined
  nodeAtPath(root: unknown, path: readonly string[]): SchemaNode | undefined
  getPath(value: unknown, path: readonly string[]): unknown
  hasPath(value: unknown, path: readonly string[]): boolean
  setPath(root: Record<string, unknown>, path: readonly string[], value: unknown): Record<string, unknown>
  deletePath(root: Record<string, unknown>, path: readonly string[]): Record<string, unknown>
}

export function getPath(value: unknown, path: readonly string[]): unknown {
  let current = value
  for (const key of path) {
    if (Array.isArray(current)) current = current[Number(key)]
    else if (typeof current === 'object' && current !== null) current = (current as Record<string, unknown>)[key]
    else return undefined
  }
  return current
}

function clone(value: unknown): unknown {
  return value === undefined ? undefined : structuredClone(value)
}

export function setPath(root: Record<string, unknown>, path: readonly string[], value: unknown): Record<string, unknown> {
  const next = clone(root) as Record<string, unknown>
  let cursor: Record<string, unknown> = next
  for (const key of path.slice(0, -1)) {
    const child = cursor[key]
    cursor[key] = typeof child === 'object' && child !== null ? clone(child) : {}
    cursor = cursor[key] as Record<string, unknown>
  }
  const last = path.at(-1)
  if (last !== undefined) cursor[last] = clone(value)
  return next
}

export function deletePath(root: Record<string, unknown>, path: readonly string[]): Record<string, unknown> {
  const next = clone(root) as Record<string, unknown>
  let cursor: unknown = next
  for (const key of path.slice(0, -1)) {
    if (typeof cursor !== 'object' || cursor === null) return next
    cursor = (cursor as Record<string, unknown>)[key]
  }
  const last = path.at(-1)
  if (typeof cursor === 'object' && cursor !== null && last !== undefined) Reflect.deleteProperty(cursor, last)
  return next
}

function nullableOnly(node: Record<string, unknown>): boolean {
  if (node.const === null) return true
  if (Array.isArray(node.enum) && node.enum.length === 1 && (node.enum as unknown[])[0] === null) return true
  return typeof node.type === 'string' ? node.type === 'null' : Array.isArray(node.type) && node.type.every(value => value === 'null')
}

function branch(node: unknown): unknown {
  if (typeof node !== 'object' || node === null) return undefined
  const record = node as Record<string, unknown>
  if (!Array.isArray(record.anyOf)) return record
  for (const candidate of record.anyOf) {
    if (typeof candidate !== 'object' || candidate === null || '$ref' in candidate) continue
    const resolved = branch(candidate) as Record<string, unknown> | undefined
    if (resolved !== undefined && !nullableOnly(resolved)) return resolved
  }
  return undefined
}

/** Traverse object properties, dict values and array items without imposing
 * another schema representation on the copied components. */
export function nodeAtPath(root: unknown, path: readonly string[]): SchemaNode | undefined {
  let current = branch(root) as Record<string, unknown> | undefined
  for (const key of path) {
    if (current === undefined) return undefined
    const declared = (current.properties as Record<string, unknown> | undefined)?.[key]
    if (declared !== undefined) current = branch(declared) as Record<string, unknown> | undefined
    else if (current.additionalProperties !== undefined) current = branch(current.additionalProperties) as Record<string, unknown> | undefined
    else if (current.items !== undefined && /^\d+$/.test(key)) current = branch(current.items) as Record<string, unknown> | undefined
    else current = undefined
  }
  if (current === undefined) return undefined
  return current as unknown as SchemaNode
}

export const schemaOperations: SettingsSchemaOperations = {
  rehydrate: serialized => serialized,
  validate: () => undefined,
  nodeAtPath,
  getPath,
  hasPath: (value, path) => getPath(value, path) !== undefined,
  setPath,
  deletePath,
}

export function namespaceView(
  namespaces: ReadonlyMap<string, SettingsNamespaceView>,
  ns: string,
): SettingsNamespaceView | undefined {
  return namespaces.get(ns)
}
