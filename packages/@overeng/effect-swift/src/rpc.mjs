import { compileDocuments } from './compiler.mjs'
import { projectSchemaDocument } from './project.mjs'

const swiftName = (tag) => tag.replace(/[^A-Za-z0-9_]/g, '_')
/** Inject the pinned Effect Schema module: the compiler owns no second Effect runtime. */
export const compileRpcGroup = ({ group, Schema, RpcSchema, unknownTags = {}, excessFields = 'reject' }) => {
  const documents = {}
  const operations = []
  const errors = new Set()
  for (const rpc of group.requests.values()) {
    const name = swiftName(rpc._tag)
    if (operations.some((op) => op.name === name)) throw new Error(`Operation identifier collision: ${name}`)
    if (RpcSchema.isStreamSchema(rpc.successSchema)) throw new Error(`Streaming is unsupported: ${rpc._tag}`)
    const errorDocument = projectSchemaDocument({ Schema, schema: rpc.errorSchema, path: `${rpc._tag}/error` })
    const errorShape = JSON.stringify(errorDocument)
    if (!errors.has(errorShape)) {
      documents[`${name}Error`] = errorDocument
      errors.add(errorShape)
    }
    const result = Schema.Union([
      Schema.Struct({ _tag: Schema.Literal('Success'), value: rpc.successSchema }),
      Schema.Struct({ _tag: Schema.Literal('Failure'), error: rpc.errorSchema }),
    ])
    const envelope = Schema.Struct({ version: Schema.Literal(2), correlationId: Schema.String, result })
    for (const [suffix, schema] of [['Request', rpc.payloadSchema], ['Response', envelope]]) {
      documents[`${name}${suffix}`] = projectSchemaDocument({ Schema, schema, path: `${rpc._tag}/${suffix}` })
    }
    operations.push({ name, tag: rpc._tag, request: rpc.payloadSchema, response: envelope })
  }
  const swift = compileDocuments({ documents, unknownTags, excessFields }) + '\n' + operations.map(({ name, tag }) => `public enum ${name}Operation {\n  public static let tag = ${JSON.stringify(tag)}\n  public static func encode(_ request: \`${name}Request\`) throws -> Data { try JSONEncoder().encode(request) }\n  public static func decode(_ data: Data) throws -> \`${name}Response\` { try JSONDecoder().decode(\`${name}Response\`.self, from: data) }\n}`).join('\n\n') + '\n'
  return { documents, operations, swift }
}
