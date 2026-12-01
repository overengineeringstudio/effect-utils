import { createHash } from 'node:crypto'

export const makeVectors = () => {
  const now = 1796068800000
  const app = 'dev.schickling.infodiet.listen'
  const id = '12345678-1234-1234-1234-123456789abc'
  // Public deterministic fixtures, NOT credentials. Fingerprints hash raw bytes, never hex text.
  const raw = Buffer.from(Array.from({ length: 32 }, (_, i) => i))
  const fingerprint = `sha256:${createHash('sha256').update(raw).digest('base64url')}`
  const invitation = { type: 'device-pairing.invitation', version: 1, app, id, code: 'A'.repeat(43), expiresAt: now + 300_000, endpoints: [{ kind: 'https', url: 'https://pair.example' }] }
  const redeem = { id, code: invitation.code, requestId: 'B'.repeat(43), deviceId: '87654321-1234-1234-1234-123456789abc', name: 'iPhone' }
  const redeemed = { deviceId: redeem.deviceId, token: 'C'.repeat(43), endpoint: invitation.endpoints[0] }
  const vectors = []
  const add = (name, kind, value, valid) => vectors.push({ name, kind, json: JSON.stringify(value), valid })
  add('https', 'Invitation', invitation, true)
  add('loopback-http', 'Invitation', { ...invitation, endpoints: [{ kind: 'https', url: 'http://127.0.0.1:8787' }] }, true)
  add('multi-transport', 'Invitation', { ...invitation, endpoints: [...invitation.endpoints, { kind: 'iroh', nodeId: raw.toString('hex'), fingerprint }, { kind: 'fabric', node: 'example-node', fingerprint }] }, true)
  for (const [name, patch] of Object.entries({ 'wrong-version': { version: 2 }, 'unknown-field': { extra: true }, 'wrong-app': { app: 'other' }, expired: { expiresAt: now }, 'too-long-ttl': { expiresAt: now + 300_001 }, 'fractional-epoch': { expiresAt: now + 0.5 }, 'string-epoch': { expiresAt: String(now + 1000) }, 'null-code': { code: null }, 'weak-code': { code: '123456' }, 'malformed-id': { id: 'x' }, 'empty-endpoints': { endpoints: [] }, 'null-endpoints': { endpoints: null } })) add(name, 'Invitation', { ...invitation, ...patch }, false)
  for (const url of ['http://example.com', 'https://u:p@example.com', 'https://example.com?a=1', 'https://example.com#x', 'file:///tmp/a', 'https://example.com:99999', 'https://example.com/%2e%2e']) add(`unsafe-url-${url}`, 'Invitation', { ...invitation, endpoints: [{ kind: 'https', url }] }, false)
  add('endpoint-extra', 'Invitation', { ...invitation, endpoints: [{ ...invitation.endpoints[0], token: invitation.code }] }, false)
  add('unknown-transport', 'Invitation', { ...invitation, endpoints: [{ kind: 'bluetooth' }] }, false)
  for (const pin of [undefined, `sha256:${'a'.repeat(64)}`, 'sha256:abc', fingerprint + '=', fingerprint.slice(0, -1) + 'B']) add(`bad-pin-${pin}`, 'Invitation', { ...invitation, endpoints: [...invitation.endpoints, { kind: 'iroh', nodeId: raw.toString('hex'), fingerprint: pin }] }, false)
  add('iroh-bad-identity', 'Invitation', { ...invitation, endpoints: [...invitation.endpoints, { kind: 'iroh', nodeId: 'x', fingerprint }] }, false)
  add('oversize', 'Invitation', { ...invitation, app: 'x'.repeat(5000) }, false)
  add('redeem', 'Redeem', redeem, true)
  add('redeem-empty-name', 'Redeem', { ...redeem, name: '' }, false)
  add('redeem-80-emoji', 'Redeem', { ...redeem, name: '😀'.repeat(80) }, true)
  add('redeem-81-emoji', 'Redeem', { ...redeem, name: '😀'.repeat(81) }, false)
  add('redeem-extra-field', 'Redeem', { ...redeem, token: invitation.code }, false)
  add('redeem-short-request', 'Redeem', { ...redeem, requestId: 'x' }, false)
  add('redeemed', 'Redeemed', redeemed, true)
  add('redeem-trailing-newline-id', 'Redeem', { ...redeem, id: id + '\n' }, false)
  add('redeem-trailing-newline-code', 'Redeem', { ...redeem, code: redeem.code + '\n' }, false)
  add('redeemed-bad-token', 'Redeemed', { ...redeemed, token: 'x' }, false)
  vectors.push({ name: 'malformed-json', kind: 'Invitation', json: '{', valid: false })
  const fingerprints = [Buffer.alloc(32), raw, Buffer.alloc(32, 255)].map((bytes) => ({ rawHex: bytes.toString('hex'), fingerprint: `sha256:${createHash('sha256').update(bytes).digest('base64url')}` }))
  return { version: 1, now, app, vectors, fingerprints }
}
