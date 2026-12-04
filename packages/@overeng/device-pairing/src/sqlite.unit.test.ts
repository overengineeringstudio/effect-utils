import { DatabaseSync } from 'node:sqlite'

import { expect, it } from 'vitest'

import { sqlitePairingStore } from './sqlite.ts'

it('initializes endpoint storage and rolls back failed authority transactions', () => {
  const db = new DatabaseSync(':memory:')
  try {
    const store = sqlitePairingStore(db)
    expect(
      db
        .prepare('PRAGMA table_info(pairing_invitations)')
        .all()
        .some((row) => row.name === 'endpoint'),
    ).toBe(true)
    db.exec('CREATE TABLE rollback_probe (value INTEGER NOT NULL)')
    expect(() =>
      store.transaction((transaction) => {
        transaction.exec('INSERT INTO rollback_probe VALUES (1)')
        throw new Error('abort')
      }),
    ).toThrow('abort')
    expect(db.prepare('SELECT count(*) AS n FROM rollback_probe').get()?.n).toBe(0)
    expect(store.transaction(() => 42)).toBe(42)
  } finally {
    db.close()
  }
})
