import { documentSchema, standard, type Output, type StandardSchemaV1 } from './schema.ts'

type Equal<TLeft, TRight> =
  (<T>() => T extends TLeft ? 1 : 2) extends <T>() => T extends TRight ? 1 : 2 ? true : false
type Assert<TValue extends true> = TValue

const text = documentSchema<string>({ type: 'string' })
const nullable = documentSchema<string | null>({ type: ['string', 'null'] })
const optional = documentSchema<string | undefined>({ type: 'string' })
const vendor: StandardSchemaV1<unknown, string> = {
  '~standard': {
    version: 1,
    vendor: 'type-regression',
    validate: (value) =>
      typeof value === 'string' ? { value } : { issues: [{ message: 'Expected string' }] },
  },
}
const adapted = standard(vendor, { type: 'string' })

// Compiled with exactOptionalPropertyTypes both on and off: failure branches must
// not add undefined to output types, while explicitly optional outputs retain it.
/** Assert document schemas retain their declared nonoptional output. */
export type DocumentOutput = Assert<Equal<Output<typeof text>, string>>
/** Assert explicitly nullable outputs retain null. */
export type NullableOutput = Assert<Equal<Output<typeof nullable>, string | null>>
/** Assert explicitly optional outputs retain undefined in either compiler mode. */
export type OptionalOutput = Assert<Equal<Output<typeof optional>, string | undefined>>
/** Assert Standard Schema adaptation does not widen successful output types. */
export type AdaptedOutput = Assert<Equal<Output<typeof adapted>, string>>
