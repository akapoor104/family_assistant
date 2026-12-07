//! Glue between the generated `Guest` trait and [`crate::Plugin`]. Used by
//! the [`crate::plugin!`] macro; not part of the public API.

use serde_json::Value;

use crate::bindings;
use crate::{Ctx, Error, Event, Plugin};

type Out<T> = Result<T, bindings::Error>;

fn parse(text: &str, what: &str) -> Result<Value, Error> {
    if text.is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    serde_json::from_str(text).map_err(|_| Error::invalid(format!("{what} is not JSON")))
}

fn finish(value: Result<Value, Error>) -> Out<String> {
    value.map(|v| v.to_string()).map_err(Into::into)
}

/// `render`.
pub fn render<P: Plugin>(c: bindings::Ctx, view: String, params: String) -> Out<String> {
    let cx = Ctx::from(c);
    finish(parse(&params, "params").and_then(|p| P::render(&cx, &view, &p)))
}

/// `action`.
pub fn action<P: Plugin>(c: bindings::Ctx, name: String, payload: String) -> Out<String> {
    let cx = Ctx::from(c);
    finish(parse(&payload, "payload").and_then(|p| P::action(&cx, &name, &p)))
}

/// `handle-event`.
pub fn handle_event<P: Plugin>(c: bindings::Ctx, e: bindings::Event) -> Out<()> {
    P::handle_event(&Ctx::from(c), &Event::from_wit(e)).map_err(Into::into)
}

/// `intake`.
pub fn intake<P: Plugin>(c: bindings::Ctx, text: String) -> Out<String> {
    finish(P::intake(&Ctx::from(c), &text))
}

/// `summary`.
pub fn summary<P: Plugin>(c: bindings::Ctx) -> Out<String> {
    finish(P::summary(&Ctx::from(c)))
}

/// `report`.
pub fn report<P: Plugin>(c: bindings::Ctx, period: String) -> Out<String> {
    finish(P::report(&Ctx::from(c), &period))
}

/// `migrate`.
pub fn migrate<P: Plugin>(c: bindings::Ctx, from: String) -> Out<()> {
    P::migrate(&Ctx::from(c), &from).map_err(Into::into)
}
