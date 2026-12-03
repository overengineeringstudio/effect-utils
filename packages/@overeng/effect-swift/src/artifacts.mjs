import { createHash } from 'node:crypto'
import { readFileSync, existsSync, mkdirSync, writeFileSync, chmodSync, statSync } from 'node:fs'
import { dirname } from 'node:path'

/** All semantic inputs must be supplied by the composition owner, including compiler sources. */
export const fingerprint = (inputs) => {
  const hash = createHash('sha256')
  for (const [name, content] of Object.entries(inputs).sort(([a], [b]) => a.localeCompare(b))) hash.update(name).update('\0').update(content).update('\0')
  return hash.digest('hex')
}
export const writeArtifacts = ({ outputs, check = false }) => {
  for (const [path, content] of Object.entries(outputs)) {
    const existing = existsSync(path) ? readFileSync(path, 'utf8') : undefined
    if (check) {
      if (existing !== content) throw new Error(`Generated drift: ${path}`)
      if ((statSync(path).mode & 0o222) !== 0) throw new Error(`Generated output is writable: ${path}`)
    } else {
      if (existing !== content) {
        mkdirSync(dirname(path), { recursive: true })
        if (existing !== undefined) chmodSync(path, 0o644)
        writeFileSync(path, content)
      }
      chmodSync(path, 0o444)
    }
  }
  return Object.keys(outputs).length
}
