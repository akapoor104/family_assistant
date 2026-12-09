//! Test plugin for fa-server's review tests (WP-6.1). Raw bindings, no SDK.
//!
//! `report` answers a section naming its subject and period. A record
//! `cfg/mode` for the subject changes that: `error` fails the call,
//! `invalid` answers a section without a title, `empty` an empty section.
//! `summary` answers a fixed card.

wit_bindgen::generate!({ world: "plugin", path: "../../../../wit" });

use family::assistant::store;

struct Reviewed;

fn mode() -> String {
    // The record is `{"mode": "..."}`, wrapped by the host.
    let raw = store::get("cfg", "mode").ok().flatten().unwrap_or_default();
    ["error", "invalid", "empty"]
        .into_iter()
        .find(|m| raw.contains(&format!("\"{m}\"")))
        .unwrap_or("")
        .to_owned()
}

impl Guest for Reviewed {
    fn render(_c: Ctx, _view: String, _params: String) -> Result<String, Error> {
        Ok(r#"{"type":"page","title":"Reviewed","children":[]}"#.into())
    }

    fn action(_c: Ctx, _name: String, _payload: String) -> Result<String, Error> {
        Ok(r#"{"ok":true}"#.into())
    }

    fn handle_event(_c: Ctx, _e: Event) -> Result<(), Error> {
        Ok(())
    }

    fn intake(_c: Ctx, _text: String) -> Result<String, Error> {
        Ok(r#"{"claim":false}"#.into())
    }

    fn summary(_c: Ctx) -> Result<String, Error> {
        Ok(r#"{"status":"ok","headline":"Doing fine","metrics":[{"label":"Entries","value":"3"}]}"#.into())
    }

    fn report(c: Ctx, period: String) -> Result<String, Error> {
        match mode().as_str() {
            "error" => Err(Error::Failed("cannot report".into())),
            "invalid" => Ok(format!(r#"{{"period":"{period}"}}"#)),
            "empty" => Ok(format!(r#"{{"period":"{period}","title":"Reviewed"}}"#)),
            _ => Ok(format!(
                r#"{{"period":"{period}","title":"Reviewed","highlights":["Highlight for {} in {period}"],"numbers":[{{"label":"Entries","value":"3"}}],"next_steps":["Plan the next one"]}}"#,
                c.subject
            )),
        }
    }

    fn migrate(_c: Ctx, _from: String) -> Result<(), Error> {
        Ok(())
    }
}

export!(Reviewed);
