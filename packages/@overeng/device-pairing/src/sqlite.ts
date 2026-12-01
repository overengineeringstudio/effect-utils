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
export interface PairingStore { transaction<T>(body: (db: PairingDatabase) => T): T }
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
  return { transaction: (body) => {
    db.exec('BEGIN IMMEDIATE')
    try { const result = body(db); db.exec('COMMIT'); return result }
    catch (error) { db.exec('ROLLBACK'); throw error }
  } }
}
