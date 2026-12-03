// Effect 4.1's JSON Schema projection deliberately omits some checks (notably RegExp flags).
// Admit checks before projection, then preserve the admitted wire constraints explicitly.
export const projectURL = import.meta.url
const reject = (path, feature) => { throw new Error(`Unsupported Effect Schema at ${path}: ${feature}`) }
const supportedChecks = new Set(['isInt', 'isFinite', 'isGreaterThan', 'isGreaterThanOrEqualTo', 'isLessThan', 'isLessThanOrEqualTo', 'isBetween', 'isMinLength', 'isMaxLength', 'isMinCodePoints', 'isMaxCodePoints', 'isPattern'])
const asciiCasePattern = (source, path) => {
  let result = ''
  for (let i = 0; i < source.length; i++) {
    const c = source[i]
    if (c === '\\') {
      const escaped = source[++i]
      if (!escaped || /[A-Za-z0-9]/.test(escaped) && !'dDsSwW'.includes(escaped)) reject(path, 'case-insensitive escaped character')
      result += '\\' + escaped
    } else if (c === '[') {
      const end = source.indexOf(']', i + 1)
      if (end < 0 || source.slice(i + 1, end).includes('\\')) reject(path, 'case-insensitive escaped character class')
      const body = source.slice(i + 1, end)
      let extra = ''
      for (let j = 0; j < body.length; j++) {
        const first = body[j]
        if (!/[A-Za-z]/.test(first)) continue
        const inverse = first === first.toLowerCase() ? first.toUpperCase() : first.toLowerCase()
        if (body[j + 1] === '-') {
          const last = body[j + 2]
          if (!last || !/[A-Za-z]/.test(last) || (first === first.toLowerCase()) !== (last === last.toLowerCase())) reject(path, 'mixed-case character range')
          extra += inverse + '-' + (last === last.toLowerCase() ? last.toUpperCase() : last.toLowerCase())
          j += 2
        } else extra += inverse
      }
      result += '[' + body + extra + ']'
      i = end
    } else if (/[A-Za-z]/.test(c)) result += `[${c.toLowerCase()}${c.toUpperCase()}]`
    else result += c
  }
  return result
}

/** Project only registered portable checks; arbitrary filters/codecs fail rather than disappear. */
export const projectSchemaDocument = ({ Schema, schema, path = '$' }) => {
  const active = new Set()
  const project = (ast, location) => {
    if (active.has(ast)) reject(location, 'recursive domain AST (use Schema.Json for recursive JSON)')
    active.add(ast)
    if (ast.encoding !== undefined) reject(location, 'semantic codec')
    const checks = []
    const admit = (check) => {
      if (check._tag === 'FilterGroup') { for (const inner of check.checks) admit(inner); return }
      const representation = check.annotations?.representation
      const id = representation?.id?.replace('effect/schema/', '')
      if (!supportedChecks.has(id)) reject(location, representation?.id ?? 'unregistered filter')
      checks.push({ id, payload: representation.payload })
    }
    for (const check of ast.checks ?? []) admit(check)
    if (ast._tag === 'Declaration' && ast.annotations?.representation?.id !== 'effect/schema/Json') reject(location, 'unregistered declaration')
    const document = Schema.toJsonSchemaDocument(Schema.make(ast), { onExcessProperty: 'error' })
    if (Object.keys(document.definitions).length) reject(location, 'named/reference projection requires explicit document composition')
    let json = document.schema
    // Raw JSON numbers are finite numbers, not Effect JSON-codec strings for NaN/Infinity.
    if (ast._tag === 'Number') {
      json = json.type === 'integer' || json.type === 'number' ? { ...json } : { type: 'number' }
      if (checks.some((check) => check.id === 'isInt')) {
        json.type = 'integer'
        json.minimum = Math.max(json.minimum ?? -Infinity, Number.MIN_SAFE_INTEGER)
        json.maximum = Math.min(json.maximum ?? Infinity, Number.MAX_SAFE_INTEGER)
      }
      for (const { id, payload } of checks) {
        if (!['isInt', 'isFinite', 'isGreaterThan', 'isGreaterThanOrEqualTo', 'isLessThan', 'isLessThanOrEqualTo', 'isBetween'].includes(id)) reject(location, `non-numeric check ${id}`)
        for (const [key, value] of Object.entries(payload ?? {})) {
          if (!['minimum', 'maximum', 'exclusiveMinimum', 'exclusiveMaximum'].includes(key) || !Number.isFinite(value)) reject(location, 'non-finite/unknown numeric bound')
          json[key] = key.toLowerCase().includes('minimum') ? Math.max(json[key] ?? -Infinity, value) : Math.min(json[key] ?? Infinity, value)
        }
      }
    }
    // The raw JSON wire profile uses omitted keys for undefined. Do not let Effect's
    // optional-to-null JSON codec projection conflate absent and explicitly null.
    if (ast._tag === 'Union' && ast.context?.isOptional && ast.types.some((type) => type._tag === 'Undefined')) {
      const types = ast.types.filter((type) => type._tag !== 'Undefined')
      if (!types.length) reject(location, 'undefined-only wire value')
      const alternatives = types.map((type, i) => project(type, `${location}/optional${i}`))
      active.delete(ast)
      return alternatives.length === 1 ? alternatives[0] : { anyOf: alternatives }
    }
    if (ast._tag === 'String') {
      delete json.minLength
      delete json.maxLength
      const patterns = checks.filter((check) => check.id === 'isPattern')
      if (patterns.length > 1) reject(location, 'multiple regular expressions')
      for (const { id, payload } of checks) {
        if (id === 'isMinCodePoints') json.minLength = Math.max(json.minLength ?? 0, payload.minCodePoints)
        if (id === 'isMaxCodePoints') json.maxLength = Math.min(json.maxLength ?? Infinity, payload.maxCodePoints)
        if (id === 'isMinLength') json['x-effect-minUTF16Length'] = Math.max(json['x-effect-minUTF16Length'] ?? 0, payload.minLength)
        if (id === 'isMaxLength') json['x-effect-maxUTF16Length'] = Math.min(json['x-effect-maxUTF16Length'] ?? Infinity, payload.maxLength)
        if (id === 'isPattern') {
          const { source, flags } = payload
          const operators = source.replace(/\[(?:\\.|[^\]\\])*\]/g, '').replace(/\\./g, '')
          if (/[^\x00-\x7f]/.test(source) || operators.includes('.') || /\(\?<|\\[pPux]/.test(source)) reject(location, 'regular expression outside portable ASCII profile')
          if (!['', 'u', 'i'].includes(flags)) reject(location, `regular expression flags ${flags}`)
          json.pattern = flags === 'i' ? asciiCasePattern(source, location) : source
        }
      }
    }
    if (ast._tag === 'Objects') {
      for (const property of ast.propertySignatures) {
        if (typeof property.name !== 'string' || !json.properties?.[property.name]) reject(location, 'non-string/projected property')
        json.properties[property.name] = project(property.type, `${location}/${property.name}`)
      }
      if (ast.indexSignatures.length && !(ast.indexSignatures.length === 1 && ast.indexSignatures[0].type.annotations?.representation?.id === 'effect/schema/Json' && ast.indexSignatures[0].parameter._tag === 'String')) reject(location, 'non-JSON dictionary')
    }
    if (ast._tag === 'Arrays') {
      if (ast.rest.length !== 1 || ast.elements.some((element) => element !== ast.rest[0])) reject(location, 'non-homogeneous tuple')
      json.items = project(ast.rest[0], `${location}/*`)
      if (json.prefixItems) json.prefixItems = json.prefixItems.map(() => json.items)
    }
    if (ast._tag === 'Union' && json.anyOf) json.anyOf = ast.types.map((type, i) => project(type, `${location}/union${i}`))
    active.delete(ast)
    return json
  }
  return { dialect: 'draft-2020-12', schema: project(schema.ast, path), definitions: {} }
}
