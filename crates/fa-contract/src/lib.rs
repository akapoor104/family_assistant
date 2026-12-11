//! The plugin contract in code.
//!
//! The authoritative contract is the files in `wit/` and `schemas/` at the
//! repository root (frozen; see CLAUDE.md). This crate embeds them so every
//! other crate checks documents against the same copy:
//!
//! - [`WIT`]: the WebAssembly interface (`wit/family-assistant.wit`);
//! - [`Schema`] and [`validate`]: the JSON Schemas, with references between
//!   them resolved from the embedded copies (never fetched);
//! - [`Manifest`]: a typed, checked `manifest.toml`;
//! - [`Version`]: plugin version ordering for hot-swap.
//!
//! No I/O happens here: callers read files and pass their contents in.

mod manifest;
mod schema;
mod version;

pub use manifest::{
    Audience, Category, DecideKind, Events, Intent, Manifest, Permissions, Schedule, Scope, Service,
    SummaryDecl, ViewDecl, WebCredential,
};
pub use schema::{Schema, validate};
pub use version::Version;

use thiserror::Error;

/// The contract version this build implements, as manifests write it.
pub const CONTRACT_VERSION: &str = "0.1";

/// Contract versions a plugin may state: the current and the previous minor
/// version (ARCHITECTURE section 3). 0.1 is the first, so it is alone.
pub const SUPPORTED_CONTRACTS: &[&str] = &["0.1"];

/// The WIT package, `family:assistant@0.1.0`.
pub const WIT: &str = include_str!("../../../wit/family-assistant.wit");

/// Whether a plugin built against `contract` can be loaded.
#[must_use]
pub fn is_supported_contract(contract: &str) -> bool {
    SUPPORTED_CONTRACTS.contains(&contract)
}

/// A document that does not meet the contract.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ContractError {
    /// Not valid JSON or TOML.
    #[error("cannot parse {what}: {message}")]
    Parse {
        /// What was being read.
        what: &'static str,
        /// The parser's message.
        message: String,
    },
    /// Fails its JSON Schema. Each entry is `<path>: <message>`.
    #[error("{schema} is invalid: {}", .errors.join("; "))]
    Schema {
        /// The schema's file name.
        schema: &'static str,
        /// What failed and where.
        errors: Vec<String>,
    },
    /// Valid against the schema but inconsistent (manifest rules the schema
    /// cannot express).
    #[error("manifest: {0}")]
    Manifest(String),
    /// The plugin states a contract version this build does not support.
    #[error("unsupported contract version {0:?} (supported: {supported})", supported = SUPPORTED_CONTRACTS.join(", "))]
    UnsupportedContract(String),
}
