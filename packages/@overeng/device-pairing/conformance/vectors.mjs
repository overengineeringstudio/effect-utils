import { createHash } from 'node:crypto'

/** Deterministic cross-language valid and invalid wire fixtures. */
export const makeVectors = () => {
  const now = 1796068800000
  const app = 'dev.schickling.infodiet.listen'
  const id = '12345678-1234-1234-1234-123456789abc'
  // Public deterministic fixtures, NOT credentials. Fingerprints hash raw bytes, never hex text.
  const raw = Buffer.from(Array.from({ length: 32 }, (_, i) => i))
  const fingerprint = `sha256:${createHash('sha256').update(raw).digest('base64url')}`
  const invitation = {
    type: 'device-pairing.invitation',
    version: 1,
    app,
    id,
    code: 'A'.repeat(43),
    expiresAt: now + 300_000,
    endpoints: [{ kind: 'https', url: 'https://pair.example' }],
  }
  // Ticket contents are opaque to the wire; clients bind them to nodeId with the iroh SDK.
  const iroh = {
    kind: 'iroh',
    nodeId: raw.toString('hex'),
    fingerprint,
    ticket: 'endpointexample',
    mediaUrl: 'https://media.example',
  }
  const redeem = {
    id,
    code: invitation.code,
    requestId: 'B'.repeat(43),
    deviceId: '87654321-1234-1234-1234-123456789abc',
    name: 'iPhone',
  }
  const redeemed = {
    deviceId: redeem.deviceId,
    token: 'C'.repeat(43),
    endpoint: invitation.endpoints[0],
  }
  const vectors = []
  const add = ({ name, kind, value, valid }) =>
    vectors.push({ name, kind, json: JSON.stringify(value), valid })
  add({ name: 'https', kind: 'Invitation', value: invitation, valid: true })
  add({
    name: 'loopback-http',
    kind: 'Invitation',
    value: { ...invitation, endpoints: [{ kind: 'https', url: 'http://127.0.0.1:8787' }] },
    valid: true,
  })
  add({
    name: 'multi-transport',
    kind: 'Invitation',
    value: {
      ...invitation,
      endpoints: [
        ...invitation.endpoints,
        iroh,
        { kind: 'fabric', node: 'example-node', fingerprint },
      ],
    },
    valid: true,
  })
  add({
    name: 'iroh-only',
    kind: 'Invitation',
    value: { ...invitation, endpoints: [iroh] },
    valid: true,
  })
  add({
    name: 'iroh-loopback-media',
    kind: 'Invitation',
    value: { ...invitation, endpoints: [{ ...iroh, mediaUrl: 'http://localhost:8787' }] },
    valid: true,
  })
  for (const [name, patch] of Object.entries({
    'iroh-missing-ticket': { ticket: undefined },
    'iroh-empty-ticket': { ticket: '' },
    'iroh-long-ticket': { ticket: 'a'.repeat(2049) },
    'iroh-missing-media': { mediaUrl: undefined },
    'iroh-unsafe-media': { mediaUrl: 'http://example.com' },
    'iroh-query-media': { mediaUrl: 'https://media.example?token=x' },
  }))
    add({
      name,
      kind: 'Invitation',
      value: { ...invitation, endpoints: [{ ...iroh, ...patch }] },
      valid: false,
    })
  for (const [name, patch] of Object.entries({
    'wrong-version': { version: 2 },
    'unknown-field': { extra: true },
    'wrong-app': { app: 'other' },
    expired: { expiresAt: now },
    'too-long-ttl': { expiresAt: now + 300_001 },
    'fractional-epoch': { expiresAt: now + 0.5 },
    'string-epoch': { expiresAt: String(now + 1000) },
    'null-code': { code: null },
    'weak-code': { code: '123456' },
    'malformed-id': { id: 'x' },
    'empty-endpoints': { endpoints: [] },
    'null-endpoints': { endpoints: null },
  }))
    add({ name, kind: 'Invitation', value: { ...invitation, ...patch }, valid: false })
  for (const url of [
    'http://example.com',
    'https://u:p@example.com',
    'https://example.com?a=1',
    'https://example.com#x',
    'file:///tmp/a',
    'https://example.com:99999',
    'https://example.com/%2e%2e',
  ])
    add({
      name: `unsafe-url-${url}`,
      kind: 'Invitation',
      value: { ...invitation, endpoints: [{ kind: 'https', url }] },
      valid: false,
    })
  add({
    name: 'endpoint-extra',
    kind: 'Invitation',
    value: { ...invitation, endpoints: [{ ...invitation.endpoints[0], token: invitation.code }] },
    valid: false,
  })
  add({
    name: 'unknown-transport',
    kind: 'Invitation',
    value: { ...invitation, endpoints: [{ kind: 'bluetooth' }] },
    valid: false,
  })
  for (const pin of [
    undefined,
    `sha256:${'a'.repeat(64)}`,
    'sha256:abc',
    fingerprint + '=',
    fingerprint.slice(0, -1) + 'B',
  ])
    add({
      name: `bad-pin-${pin}`,
      kind: 'Invitation',
      value: { ...invitation, endpoints: [...invitation.endpoints, { ...iroh, fingerprint: pin }] },
      valid: false,
    })
  add({
    name: 'iroh-bad-identity',
    kind: 'Invitation',
    value: { ...invitation, endpoints: [...invitation.endpoints, { ...iroh, nodeId: 'x' }] },
    valid: false,
  })
  add({
    name: 'redeemed-iroh',
    kind: 'Redeemed',
    value: { ...redeemed, endpoint: iroh },
    valid: true,
  })
  add({
    name: 'oversize',
    kind: 'Invitation',
    value: { ...invitation, app: 'x'.repeat(5000) },
    valid: false,
  })
  add({ name: 'redeem', kind: 'Redeem', value: redeem, valid: true })
  add({ name: 'redeem-empty-name', kind: 'Redeem', value: { ...redeem, name: '' }, valid: false })
  add({
    name: 'redeem-80-emoji',
    kind: 'Redeem',
    value: { ...redeem, name: '😀'.repeat(80) },
    valid: true,
  })
  add({
    name: 'redeem-81-emoji',
    kind: 'Redeem',
    value: { ...redeem, name: '😀'.repeat(81) },
    valid: false,
  })
  add({
    name: 'redeem-extra-field',
    kind: 'Redeem',
    value: { ...redeem, token: invitation.code },
    valid: false,
  })
  add({
    name: 'redeem-short-request',
    kind: 'Redeem',
    value: { ...redeem, requestId: 'x' },
    valid: false,
  })
  add({ name: 'redeemed', kind: 'Redeemed', value: redeemed, valid: true })
  add({
    name: 'redeem-trailing-newline-id',
    kind: 'Redeem',
    value: { ...redeem, id: id + '\n' },
    valid: false,
  })
  add({
    name: 'redeem-trailing-newline-code',
    kind: 'Redeem',
    value: { ...redeem, code: redeem.code + '\n' },
    valid: false,
  })
  add({
    name: 'redeemed-bad-token',
    kind: 'Redeemed',
    value: { ...redeemed, token: 'x' },
    valid: false,
  })
  vectors.push({ name: 'malformed-json', kind: 'Invitation', json: '{', valid: false })
  const fingerprints = [Buffer.alloc(32), raw, Buffer.alloc(32, 255)].map((bytes) => ({
    rawHex: bytes.toString('hex'),
    fingerprint: `sha256:${createHash('sha256').update(bytes).digest('base64url')}`,
  }))
  return { version: 1, now, app, vectors, fingerprints }
}
