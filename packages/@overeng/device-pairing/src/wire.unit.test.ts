import { describe, expect, it } from 'vitest'
import { Schema } from 'effect'
import vectors from '../conformance/vectors.json' with { type: 'json' }
import { encodeInvitationUri, fingerprint, parseInvitation, Redeem, Redeemed, strict } from './wire.ts'

describe('shared Swift/Effect conformance vectors', () => {
  for (const vector of vectors.vectors) {
    it(vector.name, () => {
      const decode = () => {
        if (vector.kind === 'Invitation') return parseInvitation(vector.json, vectors.app, vectors.now)
        if (vector.kind === 'Redeem') return Schema.decodeUnknownSync(Schema.fromJsonString(Redeem), strict)(vector.json)
        if (vector.kind === 'Redeemed') return Schema.decodeUnknownSync(Schema.fromJsonString(Redeemed), strict)(vector.json)
        throw new Error(`Unknown conformance kind ${vector.kind}`)
      }
      if (vector.valid) expect(decode).not.toThrow()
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
    const invitation = parseInvitation(source.json, vectors.app, vectors.now)
    const uri = encodeInvitationUri(invitation)
    expect(parseInvitation(uri, vectors.app, vectors.now)).toEqual(invitation)
    expect(() => parseInvitation(`${uri}&payload=x`, vectors.app, vectors.now)).toThrow()
    expect(() => parseInvitation(`${uri}#fragment`, vectors.app, vectors.now)).toThrow()
  })
})
