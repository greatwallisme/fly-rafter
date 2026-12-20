/**
 * Discriminated web error union (M4): transport carries wire/network
 * failures, domain carries a code + user-visible message, validation
 * covers malformed payloads/untrusted input, and unavailable marks a
 * missing capability or closed face. Classes extend Error so existing
 * `toThrow(message)` assertions and Error.message consumers keep working.
 */

export type ErrorKind = 'transport' | 'domain' | 'validation' | 'unavailable'

export interface ErrorOptions {
  cause?: unknown
}

export class TransportError extends Error {
  readonly kind = 'transport' as const
  declare readonly cause?: unknown
  constructor(message: string, options?: ErrorOptions) {
    super(message)
    this.name = 'TransportError'
    if (options?.cause !== undefined) this.cause = options.cause
  }
}

export class DomainError extends Error {
  readonly kind = 'domain' as const
  readonly code: string
  readonly details?: unknown
  declare readonly cause?: unknown
  constructor(code: string, message: string, details?: unknown, options?: ErrorOptions) {
    super(message)
    this.name = 'DomainError'
    this.code = code
    this.details = details
    if (options?.cause !== undefined) this.cause = options.cause
  }
}

export class ValidationError extends Error {
  readonly kind = 'validation' as const
  readonly field?: string
  declare readonly cause?: unknown
  constructor(message: string, fieldOrOptions?: string | ErrorOptions) {
    super(message)
    this.name = 'ValidationError'
    if (typeof fieldOrOptions === 'string') this.field = fieldOrOptions
    else if (fieldOrOptions?.cause !== undefined) this.cause = fieldOrOptions.cause
  }
}

export class UnavailableError extends Error {
  readonly kind = 'unavailable' as const
  declare readonly cause?: unknown
  constructor(message: string, options?: ErrorOptions) {
    super(message)
    this.name = 'UnavailableError'
    if (options?.cause !== undefined) this.cause = options.cause
  }
}

export type AppError = TransportError | DomainError | ValidationError | UnavailableError

export const transportError = (message: string, cause?: unknown): TransportError =>
  new TransportError(message, cause === undefined ? undefined : { cause })
export const validationError = (message: string, cause?: unknown): ValidationError =>
  new ValidationError(message, cause === undefined ? undefined : { cause })
export const unavailableError = (message: string, cause?: unknown): UnavailableError =>
  new UnavailableError(message, cause === undefined ? undefined : { cause })
export const domainError = (code: string, message: string, details?: unknown): DomainError =>
  new DomainError(code, message, details)

export function isAppError(error: unknown): error is AppError {
  return error instanceof TransportError
    || error instanceof DomainError
    || error instanceof ValidationError
    || error instanceof UnavailableError
}

export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message
  return String(error)
}
