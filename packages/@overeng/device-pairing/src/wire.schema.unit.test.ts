import { Schema } from 'effect'
import { describe, expect, it } from 'vitest'

import { Epoch, Id, Secret, Redeemed, strict } from './wire.ts'

describe('closed pairing schema primitives', () => {
  it('rejects noncanonical identifiers, secrets and timestamps', () => {
    for (const value of ['', 'A'.repeat(36), '00000000-0000-0000-0000-00000000000G'])
      expect(() => Schema.decodeUnknownSync(Id)(value)).toThrow()
    for (const value of ['', 'A'.repeat(42), 'A'.repeat(43) + '='])
      expect(() => Schema.decodeUnknownSync(Secret)(value)).toThrow()
    for (const value of [-1, 0.5, Infinity, Number.MAX_SAFE_INTEGER + 1])
      expect(() => Schema.decodeUnknownSync(Epoch)(value)).toThrow()
    expect(Schema.decodeUnknownSync(Epoch)(0)).toBe(0)
    expect(() => Schema.decodeUnknownSync(Redeemed, strict)({ extra: true })).toThrow()
  })
})
