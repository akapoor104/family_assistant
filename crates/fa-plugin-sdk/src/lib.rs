//! The Family Assistant plugin SDK.
//!
//! A plugin is a Rust crate built for `wasm32-wasip2` that implements
//! [`Plugin`] and calls [`plugin!`] once:
//!
//! ```ignore
//! use fa_plugin_sdk::prelude::*;
//!
//! struct Notes;
//!
//! impl Plugin for Notes {
//!     const NAME: &'static str = "Notes";
//!
//!     fn render(cx: &Ctx, view: &str, _params: &Value) -> Result<Value> {
//!         Ok(ui::page("Notes", vec![ui::empty("No notes yet", None)]))
//!     }
//!     fn action(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
//!         store::put("notes", "n1", payload, Put::personal())?;
//!         Ok(ui::done("Saved"))
//!     }
//!     fn summary(cx: &Ctx) -> Result<Value> {
//!         Ok(ui::summary(Status::Ok, "All good", vec![]))
//!     }
//! }
//!
//! fa_plugin_sdk::plugin!(Notes);
//! ```
//!
//! Plugins keep no state between calls and have no files, network or clock:
//! everything goes through the host services in this crate ([`store`],
//! [`bus`], [`tasks`], [`notify`], [`decide`], [`peer`], [`web`],
//! [`files`], [`log`]), and the time comes from [`Ctx::now`]. Read
//! `docs/PLUGIN_SDK.md` for the rules.

// The summary-file tests write large `json!` literals.
#![cfg_attr(test, recursion_limit = "512")]

extern crate self as fa_plugin_sdk;

#[doc(hidden)]
pub use wit_bindgen as __wit_bindgen;

/// The raw bindings generated from `wit/family-assistant.wit`. Prefer the
/// wrappers in this crate; they are here for anything the wrappers lack.
#[allow(unsafe_code, missing_docs, clippy::all)]
pub mod bindings {
    wit_bindgen::generate!({
        world: "plugin",
        path: "../../wit",
        pub_export_macro: true,
        export_macro_name: "__export_plugin",
        default_bindings_module: "fa_plugin_sdk::bindings",
        runtime_path: "fa_plugin_sdk::__wit_bindgen::rt",
    });
}

mod ctx;
mod error;
mod filter;
mod services;
pub mod summary_files;
pub mod ui;

#[doc(hidden)]
pub mod __rt;

pub use ctx::{Ctx, Event};
pub use error::{Error, Result};
pub use filter::Filter;
pub use serde_json::{Value, json};
pub use services::{
    DataClass, Put, Record, Severity, bus, decide, files, log, members, notify, packs, peer, store,
    tasks, web,
};
pub use ui::Status;

/// Everything a plugin usually needs.
pub mod prelude {
    pub use crate::{
        Ctx, DataClass, Error, Event, Filter, Plugin, Put, Record, Result, Severity, Status, Value,
        bus, decide, files, json, log, members, notify, packs, peer, store, tasks, ui, web,
    };
}

/// What a plugin implements. `render`, `action` and `summary` are required;
/// the rest have safe defaults (PLUGIN_SDK section 3).
pub trait Plugin {
    /// The plugin's display name, used by the default report.
    const NAME: &'static str;

    /// A screen description (`schemas/view.schema.json`) for `view`.
    fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value>;

    /// Runs an action. Returns a screen, or a short result such as
    /// [`ui::done`].
    fn action(cx: &Ctx, name: &str, payload: &Value) -> Result<Value>;

    /// The summary card, using only the manifest's `safe_fields`.
    fn summary(cx: &Ctx) -> Result<Value>;

    /// A subscribed event, schedule, `decide.result` or `feedback.received`.
    fn handle_event(_cx: &Ctx, _event: &Event) -> Result<()> {
        Ok(())
    }

    /// Intake text routed here. Default: not claimed.
    fn intake(_cx: &Ctx, _text: &str) -> Result<Value> {
        Ok(json!({ "claim": false }))
    }

    /// A report section for a period. Default: an empty section.
    fn report(_cx: &Ctx, period: &str) -> Result<Value> {
        Ok(json!({ "period": period, "title": Self::NAME }))
    }

    /// Upgrades this subject's records written by version `from`. Default:
    /// nothing to do.
    fn migrate(_cx: &Ctx, _from: &str) -> Result<()> {
        Ok(())
    }
}

/// Exports a [`Plugin`] implementation as the component's entry points.
/// Call it once, at the crate root.
#[macro_export]
macro_rules! plugin {
    ($plugin:ty) => {
        #[doc(hidden)]
        #[allow(unsafe_code)]
        mod __fa_plugin_export {
            use super::*;

            struct Export;

            impl $crate::bindings::Guest for Export {
                fn render(
                    c: $crate::bindings::Ctx,
                    view: String,
                    params: String,
                ) -> ::core::result::Result<String, $crate::bindings::Error> {
                    $crate::__rt::render::<$plugin>(c, view, params)
                }
                fn action(
                    c: $crate::bindings::Ctx,
                    name: String,
                    payload: String,
                ) -> ::core::result::Result<String, $crate::bindings::Error> {
                    $crate::__rt::action::<$plugin>(c, name, payload)
                }
                fn handle_event(
                    c: $crate::bindings::Ctx,
                    e: $crate::bindings::Event,
                ) -> ::core::result::Result<(), $crate::bindings::Error> {
                    $crate::__rt::handle_event::<$plugin>(c, e)
                }
                fn intake(
                    c: $crate::bindings::Ctx,
                    text: String,
                ) -> ::core::result::Result<String, $crate::bindings::Error> {
                    $crate::__rt::intake::<$plugin>(c, text)
                }
                fn summary(
                    c: $crate::bindings::Ctx,
                ) -> ::core::result::Result<String, $crate::bindings::Error> {
                    $crate::__rt::summary::<$plugin>(c)
                }
                fn report(
                    c: $crate::bindings::Ctx,
                    period: String,
                ) -> ::core::result::Result<String, $crate::bindings::Error> {
                    $crate::__rt::report::<$plugin>(c, period)
                }
                fn migrate(
                    c: $crate::bindings::Ctx,
                    from: String,
                ) -> ::core::result::Result<(), $crate::bindings::Error> {
                    $crate::__rt::migrate::<$plugin>(c, from)
                }
            }

            $crate::bindings::__export_plugin!(Export with_types_in $crate::bindings);
        }
    };
}
