//! Friendlier wording from the local model, optional and asynchronous.
//!
//! The built-in messages (`coach.rs`) are always shown. When the member has
//! turned on "friendlier wording", a check-in also asks `decide.generate`
//! for one sentence, with data class `sensitive`: the gateway keeps that on
//! the local model and never sends it to a hosted one (rule 6). The answer
//! arrives later as `decide.result` (DECISIONS 317) and replaces the built-in
//! text for the rest of that day. If `decide` is unavailable, or the answer
//! is empty, medical or odd, nothing changes.

use fa_plugin_sdk::prelude::*;

use crate::coach;
use crate::model::{self, Habit, Settings, Wording};
use crate::stats;
use crate::who::Who;

/// Asks for wording once a day for a habit, after a check-in. Never fails
/// the check-in: any problem leaves the built-in text in place.
pub fn maybe_request(cx: &Ctx, settings: &Settings, who: &Who, h: &mut Habit) {
    if !settings.ai_wording || h.asked_day == cx.today() {
        return;
    }
    let Ok(all) = model::checkins(&h.id) else {
        return;
    };
    let met = stats::met_days(h, &all);
    let s = stats::compute(h, &met, model::today_number(cx));
    let prompt = coach::prompt(
        h.kind,
        who.voice,
        who.audience,
        s.streak,
        stats::streak_unit(h, s.streak),
        s.done_today,
    );
    h.asked_day = cx.today().to_owned();
    match decide::generate(&prompt, DataClass::Sensitive, &h.tag()) {
        Ok(request) => {
            h.pending = Some(model::Pending {
                request,
                day: cx.today().to_owned(),
            });
        }
        // Not available is normal (rule 7): the built-in text stays.
        Err(e) if e.is_unavailable() => {}
        Err(_) => log::warn("a wording request failed"),
    }
    if let Err(e) = model::save_habit(h) {
        log::warn(&format!("could not save a habit: {e}"));
    }
}

/// `decide.result`: keeps the wording a request was waiting for.
pub fn handle_result(cx: &Ctx, event: &Event) -> Result<()> {
    let p = &event.payload;
    let Some(id) = p
        .get("tag")
        .and_then(Value::as_str)
        .and_then(|t| t.strip_prefix("msg:"))
    else {
        return Ok(());
    };
    let Some(mut h) = model::habit(id)? else {
        return Ok(());
    };
    let request = p.get("request").and_then(Value::as_str).unwrap_or("");
    // A duplicate or a stale answer finds no matching marker.
    if h.pending.as_ref().is_none_or(|m| m.request != request) {
        return Ok(());
    }
    h.pending = None;
    if p.get("ok").and_then(Value::as_bool) == Some(true)
        && let Some(text) = p
            .get("text")
            .and_then(Value::as_str)
            .and_then(coach::accept)
    {
        h.wording = Some(Wording {
            text,
            day: cx.today().to_owned(),
        });
    }
    model::save_habit(&h)
}
