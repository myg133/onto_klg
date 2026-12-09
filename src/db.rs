use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

use crate::error::{Error, Result};

pub const SCHEMA_VERSION: &str = "1";
const SCHEMA: &str = include_str!("sqlite_schema.sql");

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA foreign_keys=ON;
         PRAGMA synchronous=NORMAL;",
    )?;
    conn.execute_batch(SCHEMA)?;
    let version: Option<String> = conn
        .query_row("SELECT v FROM meta WHERE k='schema_version'", [], |r| {
            r.get(0)
        })
        .optional()?;
    match version {
        Some(v) if v == SCHEMA_VERSION => {}
        Some(v) => {
            return Err(Error::new(
                "E_SCHEMA_VERSION",
                format!("database schema_version {v}, expected {SCHEMA_VERSION}"),
            ))
        }
        None => {
            conn.execute(
                "INSERT INTO meta(k, v) VALUES ('schema_version', ?1)",
                [SCHEMA_VERSION],
            )?;
        }
    }
    Ok(conn)
}

pub fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

pub fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT v FROM meta WHERE k = ?1", [key], |r| r.get(0))
        .optional()?)
}

pub fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta(k, v) VALUES (?1, ?2)
         ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        [key, value],
    )?;
    Ok(())
}

pub fn table_count(conn: &Connection, table: &str) -> Result<i64> {
    let allowed = [
        "document",
        "chunk",
        "claim",
        "pending_claim",
        "proposal",
        "outbox",
        "entity",
        "meta",
    ];
    if !allowed.contains(&table) {
        return Err(Error::new("E_INTERNAL", format!("unknown table {table}")));
    }
    let sql = format!("SELECT COUNT(*) FROM {table}");
    Ok(conn.query_row(&sql, [], |r| r.get(0))?)
}

pub fn vacuum_into(conn: &Connection, dest: &Path) -> Result<()> {
    let escaped = dest.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{escaped}'"))?;
    Ok(())
}

pub fn tx<T>(conn: &Connection, f: impl FnOnce() -> Result<T>) -> Result<T> {
    conn.execute_batch("BEGIN")?;
    match f() {
        Ok(value) => {
            conn.execute_batch("COMMIT")?;
            Ok(value)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}
