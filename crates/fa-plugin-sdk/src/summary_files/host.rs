//! The host services the summary-file flows use, behind a trait so the logic
//! can run in a unit test without a plugin host.

use serde_json::Value;

use crate::{Filter, Put, Record, Result, files, store};

/// The store and file operations the flows need. [`Wit`] is the real one;
/// tests use an in-memory one.
pub trait Host {
    /// One record of this plugin for the call's subject.
    fn get(&self, collection: &str, id: &str) -> Result<Option<Record>>;
    /// Creates or replaces a record.
    fn put(&self, collection: &str, id: &str, body: &Value, opts: Put) -> Result<()>;
    /// Deletes a record. True if it existed.
    fn delete(&self, collection: &str, id: &str) -> Result<bool>;
    /// Records matching a filter.
    fn query(&self, collection: &str, filter: &Filter) -> Result<Vec<Record>>;
    /// The text of an uploaded file (`files.text`).
    fn file_text(&self, id: &str) -> Result<Option<String>>;
    /// Deletes an uploaded file (`files.delete`).
    fn file_delete(&self, id: &str) -> Result<bool>;
}

/// The real host services: [`store`] and [`files`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Wit;

impl Host for Wit {
    fn get(&self, collection: &str, id: &str) -> Result<Option<Record>> {
        store::get(collection, id)
    }

    fn put(&self, collection: &str, id: &str, body: &Value, opts: Put) -> Result<()> {
        store::put(collection, id, body, opts)
    }

    fn delete(&self, collection: &str, id: &str) -> Result<bool> {
        store::delete(collection, id)
    }

    fn query(&self, collection: &str, filter: &Filter) -> Result<Vec<Record>> {
        store::query(collection, filter)
    }

    fn file_text(&self, id: &str) -> Result<Option<String>> {
        files::text(id)
    }

    fn file_delete(&self, id: &str) -> Result<bool> {
        files::delete(id)
    }
}
