import type { SQLInputValue, SQLOutputValue } from 'node:sqlite'

/** Drivers supply synchronous statements; all authority operations run under one write lock. */
export interface PairingDatabase {
  exec(sql: string): void
  prepare(sql: string): {
    get(...values: SQLInputValue[]): Record<string, SQLOutputValue> | undefined
    all(...values: SQLInputValue[]): Record<string, SQLOutputValue>[]
    run(...values: SQLInputValue[]): unknown
  }
}
/** Serialize authority operations under a database write transaction. */
export interface PairingStore {
  transaction<T>(body: (db: PairingDatabase) => T): T
}
/** Initialize pairing tables and adapt a synchronous SQLite driver. */
export const sqlitePairingStore = (db: PairingDatabase): PairingStore => {
  db.exec(`CREATE TABLE IF NOT EXISTS pairing_devices (
    id TEXT PRIMARY KEY, name TEXT NOT NULL, platform TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL, sponsor TEXT, revoked_at INTEGER);
    CREATE TABLE IF NOT EXISTS pairing_invitations (
    id TEXT PRIMARY KEY, code_hash TEXT NOT NULL, expires_at INTEGER NOT NULL, sponsor TEXT NOT NULL,
    redeemed_device TEXT, request_hash TEXT, receipt TEXT, receipt_until INTEGER);
    CREATE TABLE IF NOT EXISTS pairing_audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, actor TEXT NOT NULL, action TEXT NOT NULL, subject TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS pairing_migrations (id TEXT PRIMARY KEY);`)
  // One-shot additive expansion; PairingService backfills NULL rows with its configured HTTPS authority.
  const hasEndpoint = () =>
    db
      .prepare('PRAGMA table_info(pairing_invitations)')
      .all()
      .some((row) => row.name === 'endpoint')
  if (hasEndpoint() === false) {
    // A concurrent opener may win the ALTER; only its absence afterwards is a failure.
    try {
      db.exec('ALTER TABLE pairing_invitations ADD COLUMN endpoint TEXT')
    } catch (error) {
      if (hasEndpoint() === false) throw error
    }
  }
  return {
    transaction: (body) => {
      db.exec('BEGIN IMMEDIATE')
      try {
        const result = body(db)
        db.exec('COMMIT')
        return result
      } catch (error) {
        db.exec('ROLLBACK')
        throw error
      }
    },
  }
}
