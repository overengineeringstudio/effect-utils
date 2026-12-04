import { describe, expect, it } from 'vitest'

import { AdmissionError, hasNumericFloats, integerRanges, reject, tagFields } from './mod.ts'
import type { ContractIR } from './mod.ts'

describe('shared contract IR', () => {
  it('keeps named references and deterministically deduplicates discriminator fields', () => {
    const ir: ContractIR = {
      irVersion: 1,
      contract: 'Result',
      defs: {
        Payload: { kind: 'struct', fields: [] },
        Result: {
          kind: 'taggedUnion',
          tagField: 'status',
          variants: [{ tag: 'Ok', ref: 'Payload' }],
        },
        Event: { kind: 'taggedUnion', tagField: '_tag', variants: [] },
        Other: { kind: 'taggedUnion', tagField: 'status', variants: [] },
      },
    }
    expect(tagFields(ir)).toEqual(['_tag', 'status'])
    expect(ir.defs.Result).toMatchObject({ variants: [{ tag: 'Ok', ref: 'Payload' }] })
    expect(hasNumericFloats(ir)).toBe(false)
  })

  it('retains nested finite-float policy and safe integer widths', () => {
    const ir: ContractIR = {
      irVersion: 1,
      contract: 'Samples',
      defs: {
        Samples: { kind: 'alias', type: { kind: 'array', item: { kind: 'f32' } } },
      },
    }
    expect(hasNumericFloats(ir)).toBe(true)
    expect(integerRanges.i64).toEqual([-Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER])
  })

  it('preserves structured diagnostic paths, remedies and public error messages', () => {
    const error = new AdmissionError('Root.field', 'custom filter', 'use a registered check')
    expect(error).toMatchObject({
      _tag: 'AdmissionError',
      path: 'Root.field',
      feature: 'custom filter',
      remedy: 'use a registered check',
    })
    expect(() => reject(error.path, error.feature, error.remedy)).toThrowError(error)
  })
})
