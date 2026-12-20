import { describe, expect, it } from 'vitest'
import {
  DomainError,
  TransportError,
  UnavailableError,
  ValidationError,
  errorMessage,
  isAppError,
  transportError,
  domainError,
  unavailableError,
} from '../../src/api/errors.ts'

describe('web error union', () => {
  it('preserves messages and classifies each discriminated kind', () => {
    const errors = [
      transportError('wire failed'),
      domainError('session/busy', 'session busy', { id: 's1' }),
      new ValidationError('invalid frame', 'frame'),
      unavailableError('not connected'),
    ]
    expect(errors.map(error => error.kind)).toEqual(['transport', 'domain', 'validation', 'unavailable'])
    expect(errors.map(error => error.message)).toEqual([
      'wire failed',
      'session busy',
      'invalid frame',
      'not connected',
    ])
    for (const error of errors) expect(isAppError(error)).toBe(true)
    expect(errors[0]).toBeInstanceOf(TransportError)
    expect(errors[1]).toBeInstanceOf(DomainError)
    expect(errors[2]).toBeInstanceOf(ValidationError)
    expect(errors[2] instanceof ValidationError ? errors[2].field : undefined).toBe('frame')
    expect(errors[3]).toBeInstanceOf(UnavailableError)
    expect(errorMessage(new Error('plain'))).toBe('plain')
    expect(errorMessage('text')).toBe('text')
  })

  it('keeps causes without changing the visible message', () => {
    const cause = new Error('root')
    const error = transportError('outer', cause)
    expect(error.message).toBe('outer')
    expect(error.cause).toBe(cause)
  })
})
