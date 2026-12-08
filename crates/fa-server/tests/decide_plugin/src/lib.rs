//! Test plugin for fa-server's decide tests. Raw bindings, no SDK.
//!
//! Actions (the answer's message is the request id or the outcome):
//! - `generate`: `decide.generate("Gift ideas for Sam", personal, {"tag":"gifts"})`
//! - `generate_high`: the same with `quality: high`, public text
//! - `generate_bad_opts`: unknown option field, answers the error kind
//! - `classify`: `decide.classify("Which?", ["red","blue"], "{}", personal)`
//! - `classify_bad`: no options, answers the error kind
//! - `research_sensitive`: answers the error kind
//! - `research`: `decide.research("Best family tents", public, {"tag":"tents","max_words":60})`
//! - `research_personal`: a personal question naming an email address
//!
//! `handle-event` stores each `decide.result` payload as `results/<n>`
//! where `<n>` is the request id, and counts deliveries.

wit_bindgen::generate!({ world: "plugin", path: "../../../../wit" });

use family::assistant::decide;
use family::assistant::store;
use family::assistant::types::DataClass;

struct Decider;

fn err_kind(e: &Error) -> &'static str {
    match e {
        Error::Invalid(_) => "invalid",
        Error::Denied(_) => "denied",
        Error::Unavailable(_) => "unavailable",
        Error::Failed(_) => "failed",
    }
}

fn ok(message: &str) -> String {
    let mut out = String::from(r#"{"ok":true,"message":""#);
    for c in message.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push_str("\"}");
    out
}

fn opts(class: DataClass) -> store::PutOptions {
    store::PutOptions { data_class: class, private: false, schema: 1 }
}

/// The `request` in a payload like `{"request":"req_...","ok":true}`.
fn request_of(payload: &str) -> String {
    payload
        .split("\"request\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or("unknown")
        .to_owned()
}

impl Guest for Decider {
    fn render(_c: Ctx, _view: String, _params: String) -> Result<String, Error> {
        Ok(r#"{"type":"page","title":"Decider","children":[]}"#.into())
    }

    fn action(_c: Ctx, name: String, _payload: String) -> Result<String, Error> {
        let outcome = match name.as_str() {
            "generate" => decide::generate(
                "Gift ideas for Sam",
                DataClass::Personal,
                r#"{"tag":"gifts"}"#,
            ),
            "generate_high" => decide::generate(
                "Name a color",
                DataClass::Public,
                r#"{"tag":"hi","quality":"high"}"#,
            ),
            "generate_bad_opts" => {
                decide::generate("x", DataClass::Personal, r#"{"bogus":1}"#)
            }
            "classify" => decide::classify(
                "Which?",
                &["red".to_owned(), "blue".to_owned()],
                "{}",
                DataClass::Personal,
            ),
            "classify_bad" => decide::classify("Which?", &[], "{}", DataClass::Personal),
            "research" => decide::research(
                "Best family tents",
                DataClass::Public,
                r#"{"tag":"tents","max_words":60}"#,
            ),
            "research_personal" => decide::research(
                "Gift ideas for my friend alice@example.org",
                DataClass::Personal,
                r#"{"tag":"friend"}"#,
            ),
            "research_sensitive" => decide::research("x", DataClass::Sensitive, "{}"),
            _ => return Err(Error::Invalid("unknown action".into())),
        };
        Ok(ok(&match outcome {
            Ok(text) => text,
            Err(e) => format!("error={}", err_kind(&e)),
        }))
    }

    fn handle_event(_c: Ctx, e: Event) -> Result<(), Error> {
        if e.topic != "decide.result" {
            return Ok(());
        }
        // `payload` is JSON text, so it can be embedded as the record body.
        let body = format!(r#"{{"payload":{},"class":"{}"}}"#, e.payload, match e.data_class {
            DataClass::Public => "public",
            _ => "personal",
        });
        store::put("results", &request_of(&e.payload), &body, opts(DataClass::Personal))
    }

    fn intake(_c: Ctx, _text: String) -> Result<String, Error> {
        Ok(r#"{"claim":false}"#.into())
    }

    fn summary(_c: Ctx) -> Result<String, Error> {
        Ok(r#"{"status":"ok","headline":"Decider","metrics":[]}"#.into())
    }

    fn report(_c: Ctx, period: String) -> Result<String, Error> {
        Ok(format!(r#"{{"period":"{period}","title":"Decider"}}"#))
    }

    fn migrate(_c: Ctx, _from: String) -> Result<(), Error> {
        Ok(())
    }
}

export!(Decider);
