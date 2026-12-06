//! Shared types: ids, roles, modes, consent levels, data classes, the event
//! envelope and errors.
//!
//! This crate has no I/O: it does not read the clock, generate random ids or
//! touch storage. Callers that need a new id or the current time create them
//! and pass them in.

mod class;
mod consent;
mod error;
mod event;
mod id;
mod role;

pub use class::DataClass;
pub use consent::{Audience, ConsentLevel, Group};
pub use error::CoreError;
pub use event::{Event, Timestamp, Topic};
pub use id::{
    EventId, FeedId, FeedbackId, FileId, HouseholdId, MemberId, PluginId, RequestId, Subject,
    TaskId,
};
pub use role::{Mode, Role};
