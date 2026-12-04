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

const scheme = 'example-pairing'

describe('shared Swift/Effect conformance vectors', () => {
  for (const vector of vectors.vectors) {
    it(vector.name, () => {
      const decode = () => {
        if (vector.kind === 'Invitation')
          return parseInvitation({
            input: vector.json,
            expectedApp: vectors.app,
            now: vectors.now,
            scheme,
          })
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
      scheme,
    })
    const uri = encodeInvitationUri({ invitation, scheme })
    expect(
      parseInvitation({ input: uri, expectedApp: vectors.app, now: vectors.now, scheme }),
    ).toEqual(invitation)
    expect(uri.startsWith(`${scheme}://pair?payload=`)).toBe(true)
    expect(() =>
      parseInvitation({
        input: uri,
        expectedApp: vectors.app,
        now: vectors.now,
        scheme: 'other-pairing',
      }),
    ).toThrow()
    expect(() =>
      parseInvitation({
        input: `${uri}&payload=x`,
        expectedApp: vectors.app,
        now: vectors.now,
        scheme,
      }),
    ).toThrow()
    expect(() =>
      parseInvitation({
        input: `${uri}#fragment`,
        expectedApp: vectors.app,
        now: vectors.now,
        scheme,
      }),
    ).toThrow()
  })
  it('requires an explicit scheme from both typed and JavaScript callers', () => {
    const source = vectors.vectors.find((vector) => vector.name === 'https')!
    const invitation = parseInvitation({
      input: source.json,
      expectedApp: vectors.app,
      now: vectors.now,
      scheme,
    })
    // @ts-expect-error The generic encoder has no app-specific default.
    expect(() => encodeInvitationUri({ invitation })).toThrow()
    expect(() =>
      // @ts-expect-error The generic decoder has no app-specific default, including raw JSON.
      parseInvitation({ input: source.json, expectedApp: vectors.app, now: vectors.now }),
    ).toThrow()
  })
})
