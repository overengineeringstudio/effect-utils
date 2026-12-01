import { Schema } from 'effect'
import { describe, expect, it } from 'vitest'

import vectors from '../conformance/vectors.json' with { type: 'json' }
import {
  encodeInvitationUri,
  fingerprint,
  parseInvitation,
  Redeem,
  Redeemed,
  strict,
} from './wire.ts'

describe('shared Swift/Effect conformance vectors', () => {
  for (const vector of vectors.vectors) {
    it(vector.name, () => {
      const decode = () => {
        if (vector.kind === 'Invitation')
          return parseInvitation({ input: vector.json, expectedApp: vectors.app, now: vectors.now })
        if (vector.kind === 'Redeem')
          return Schema.decodeSync(Schema.fromJsonString(Redeem), strict)(vector.json)
        if (vector.kind === 'Redeemed')
          return Schema.decodeSync(Schema.fromJsonString(Redeemed), strict)(vector.json)
        throw new Error(`Unknown conformance kind ${vector.kind}`)
      }
      if (vector.valid === true) expect(decode).not.toThrow()
      else expect(decode).toThrow()
    })
  }
  for (const vector of vectors.fingerprints) {
    it(`fingerprint ${vector.rawHex.slice(0, 8)}`, async () => {
      const bytes = new Uint8Array(vector.rawHex.match(/../gu)!.map((value) => parseInt(value, 16)))
      expect(await fingerprint(bytes)).toBe(vector.fingerprint)
    })
  }
  it('roundtrips URI without accepting duplicate payloads or fragments', () => {
    const source = vectors.vectors.find((vector) => vector.name === 'https')!
    const invitation = parseInvitation({
      input: source.json,
      expectedApp: vectors.app,
      now: vectors.now,
    })
    const uri = encodeInvitationUri({ invitation })
    expect(parseInvitation({ input: uri, expectedApp: vectors.app, now: vectors.now })).toEqual(
      invitation,
    )
    expect(() =>
      parseInvitation({ input: `${uri}&payload=x`, expectedApp: vectors.app, now: vectors.now }),
    ).toThrow()
    expect(() =>
      parseInvitation({ input: `${uri}#fragment`, expectedApp: vectors.app, now: vectors.now }),
    ).toThrow()
  })
})
