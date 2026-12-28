//! The SQLite session persistence backend (dsh
//! `session-persistence-sqlite`): one row per event, derived tables, cold
//! archives, legacy JSONL import, and routing records.

pub mod backend;
pub mod cold;
pub mod derive;
pub mod handle;
pub mod row;
pub mod schema;
pub mod sql;
pub mod store;
pub mod store_cold;

#[cfg(test)]
mod tests;

pub use backend::SqliteBackend;
