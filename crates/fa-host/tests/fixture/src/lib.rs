//! Test plugin for fa-host. Written against the raw bindings (no SDK) so the
//! host's tests do not depend on fa-plugin-sdk.

wit_bindgen::generate!({ world: "plugin", path: "../../../../wit" });

use family::assistant::types::DataClass;
use family::assistant::{bus, decide, log, members, packs, peer, store, tasks};

struct Fixture;

fn err_kind(e: &Error) -> &'static str {
    match e {
        Error::Invalid(_) => "invalid",
        Error::Denied(_) => "denied",
        Error::Unavailable(_) => "unavailable",
        Error::Failed(_) => "failed",
    }
}

fn page(title: &str) -> String {
    format!(r#"{{"type":"page","title":{},"children":[]}}"#, json_str(title))
}

fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The `id` in a payload like `{"id":"tsk_1"}` (the fixture has no JSON parser).
fn id_of(payload: &str) -> String {
    payload
        .split("\"id\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_default()
        .to_owned()
}

fn ok(message: &str) -> String {
    format!(r#"{{"ok":true,"message":{}}}"#, json_str(message))
}

fn opts(class: DataClass) -> store::PutOptions {
    store::PutOptions { data_class: class, private: false, schema: 1 }
}

impl Guest for Fixture {
    fn render(c: Ctx, view: String, _params: String) -> Result<String, Error> {
        match view.as_str() {
            "home" => {
                let notes = store::query("notes", "{}")?;
                Ok(page(&format!("{} notes={}", c.subject, notes.matches("\"collection\"").count())))
            }
            "probe" => {
                // Everything here must be denied or empty inside the sandbox.
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let fs = std::fs::read_dir("/").is_ok() || std::fs::read("/etc/passwd").is_ok();
                let env = std::env::vars().count();
                let net = std::net::TcpStream::connect("127.0.0.1:80").is_ok();
                Ok(page(&format!("clock={secs} fs={fs} env={env} net={net} now={}", c.now)))
            }
            "spin" => {
                let mut x: u64 = 0;
                loop {
                    x = x.wrapping_add(1);
                    std::hint::black_box(x);
                }
            }
            "hog" => {
                let mut blocks = Vec::new();
                for _ in 0..1000 {
                    blocks.push(vec![1u8; 1024 * 1024]);
                }
                Ok(page(&format!("{}", blocks.len())))
            }
            "bad" => Ok(r#"{"type":"page","title":"x","children":[{"type":"html"}]}"#.into()),
            _ => Ok(page(&view)),
        }
    }

    fn action(_c: Ctx, name: String, payload: String) -> Result<String, Error> {
        match name.as_str() {
            "add" => {
                store::put("notes", "n1", &payload, opts(DataClass::Personal))?;
                Ok(ok("saved"))
            }
            "add_private" => {
                let o = store::PutOptions { private: true, ..opts(DataClass::Personal) };
                store::put("notes", "p1", &payload, o)?;
                Ok(ok("saved"))
            }
            "get" => {
                let found = store::get("notes", "n1")?.is_some();
                Ok(ok(&format!("found={found}")))
            }
            "delete" => Ok(ok(&format!("deleted={}", store::delete("notes", "n1")?))),
            "put_sensitive" => {
                store::put("notes", "s1", "{}", opts(DataClass::Sensitive))?;
                Ok(ok("saved"))
            }
            "publish" => {
                let id = bus::publish("note.added", r#"{"note":"n1"}"#, DataClass::Personal)?;
                Ok(ok(&id))
            }
            "publish_undeclared" => {
                bus::publish("other.topic", "{}", DataClass::Personal)?;
                Ok(ok("published"))
            }
            "publish_sensitive" => {
                bus::publish("note.added", "{}", DataClass::Sensitive)?;
                Ok(ok("published"))
            }
            n if n.starts_with("rules:") => Ok(ok(&match decide::rules(&n["rules:".len()..], &payload) {
                Ok(answer) => answer,
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            "services" => {
                // tasks is granted but not built yet; decide is not granted.
                let t = tasks::upsert("{}").err().map(|e| err_kind(&e)).unwrap_or("ok");
                let d = decide::rules("t", "{}").err().map(|e| err_kind(&e)).unwrap_or("ok");
                Ok(ok(&format!("tasks={t} decide={d}")))
            }
            // The tasks service: the payload is the task (or {"id":...}, or the filter); the answer names the error kind, if any.
            "task_upsert" => Ok(ok(&match tasks::upsert(&payload) {
                Ok(id) => id,
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            "task_complete" => Ok(ok(&match tasks::complete(&id_of(&payload)) {
                Ok(()) => "done".to_owned(),
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            "task_remove" => Ok(ok(&match tasks::remove(&id_of(&payload)) {
                Ok(()) => "removed".to_owned(),
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            "task_list" => Ok(ok(&match tasks::list(&payload) {
                Ok(list) => list,
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            // Another plugin's summary; the payload is {"id":"<plugin>"}.
            "peer" => Ok(ok(&match peer::summary(&id_of(&payload)) {
                Ok(Some(card)) => card,
                Ok(None) => "none".to_owned(),
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            // A data pack; the payload is {"id":"<pack>"}.
            // Messages are short, so only whether the host marked it reviewed.
            "pack" => Ok(ok(&match packs::get(&id_of(&payload)) {
                Ok(pack) if pack.contains("\"reviewed\":true") => "reviewed".to_owned(),
                Ok(pack) if pack.contains("\"reviewed\":false") => "unreviewed".to_owned(),
                Ok(_) => "no reviewed flag".to_owned(),
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            "members" => Ok(ok(&match members::list() {
                Ok(list) => list,
                Err(e) => format!("error={}", err_kind(&e)),
            })),
            "log" => {
                for i in 0..200 {
                    log::info(&format!("line {i}\nwith newline"));
                }
                Ok(ok("logged"))
            }
            "fail" => Err(Error::Invalid("bad payload".into())),
            "panic" => panic!("boom"),
            _ => Ok("not json".into()),
        }
    }

    fn handle_event(_c: Ctx, e: Event) -> Result<(), Error> {
        let body = format!(r#"{{"topic":{}}}"#, json_str(&e.topic));
        store::put("events", "last", &body, opts(DataClass::Personal))
    }

    fn intake(_c: Ctx, _text: String) -> Result<String, Error> {
        Ok(r#"{"claim":false}"#.into())
    }

    fn summary(_c: Ctx) -> Result<String, Error> {
        // What a peer call from inside a summary gets (never an answer:
        // `denied` without the service, `unavailable` inside a peer call).
        let nested = match peer::summary("fixture") {
            Ok(_) => "answered",
            Err(e) => err_kind(&e),
        };
        Ok(format!(
            r#"{{"status":"ok","headline":"All good","metrics":[{{"label":"peer","value":"{nested}"}}]}}"#
        ))
    }

    fn report(_c: Ctx, period: String) -> Result<String, Error> {
        Ok(format!(r#"{{"period":{},"title":"Notes"}}"#, json_str(&period)))
    }

    fn migrate(_c: Ctx, from: String) -> Result<(), Error> {
        if from == "9.9.9" {
            return Err(Error::Failed("cannot migrate".into()));
        }
        if let Some(record) = store::get("notes", "n1")? {
            let _ = record;
            store::put("notes", "n1", r#"{"migrated":true}"#, store::PutOptions { schema: 2, ..opts(DataClass::Personal) })?;
        }
        Ok(())
    }
}

export!(Fixture);
