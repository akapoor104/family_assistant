//! Checks the contract files themselves: every example in `schemas/examples`
//! validates (or fails, for `invalid-*`), every schema is wired in, the WIT
//! parses, and the API spec only references things that exist.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use fa_contract::{CONTRACT_VERSION, Manifest, Schema, WIT, validate};
use serde_json::Value;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn schemas_dir() -> PathBuf {
    repo().join("schemas")
}

fn schema_for_dir(dir: &str) -> Schema {
    let file = format!("{dir}.schema.json");
    *Schema::ALL
        .iter()
        .find(|s| s.file() == file)
        .unwrap_or_else(|| panic!("examples/{dir} matches no schema"))
}

#[test]
fn examples_validate_as_named() {
    let mut covered = BTreeSet::new();
    let mut count = 0;
    for dir in fs::read_dir(schemas_dir().join("examples")).unwrap() {
        let dir = dir.unwrap().path();
        let dir_name = dir.file_name().unwrap().to_str().unwrap().to_owned();
        let schema = schema_for_dir(&dir_name);
        let (mut valid, mut invalid) = (0, 0);
        for file in fs::read_dir(&dir).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let text = fs::read_to_string(&path).unwrap();
            let result = if schema == Schema::Manifest {
                assert!(name.ends_with(".toml"), "{name}: manifests are TOML");
                Manifest::from_toml(&text).map(|_| ())
            } else {
                let value: Value = serde_json::from_str(&text)
                    .unwrap_or_else(|e| panic!("{dir_name}/{name}: {e}"));
                validate(schema, &value)
            };
            if name.starts_with("valid-") {
                valid += 1;
                result.unwrap_or_else(|e| panic!("{dir_name}/{name} should be valid: {e}"));
            } else if name.starts_with("invalid-") {
                invalid += 1;
                assert!(result.is_err(), "{dir_name}/{name} should be invalid");
            } else {
                panic!("{dir_name}/{name}: name must start with valid- or invalid-");
            }
            count += 1;
        }
        assert!(
            valid > 0 && invalid > 0,
            "{dir_name} needs valid and invalid examples"
        );
        covered.insert(schema.file());
    }
    for schema in Schema::ALL {
        assert!(
            covered.contains(schema.file()),
            "no examples for {}",
            schema.file()
        );
    }
    assert!(count >= 40, "only {count} examples");
}

#[test]
fn every_schema_file_is_known_and_well_formed() {
    let known: BTreeSet<&str> = Schema::ALL.iter().map(|s| s.file()).collect();
    for entry in fs::read_dir(schemas_dir()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.ends_with(".schema.json") {
            continue;
        }
        assert!(
            known.contains(name) || name == "common.schema.json",
            "{name} is not listed in fa_contract::Schema"
        );
        let value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            value["$schema"], "https://json-schema.org/draft/2020-12/schema",
            "{name}"
        );
        assert_eq!(
            value["$id"],
            format!("https://family-assistant.invalid/schemas/{name}"),
            "{name}"
        );
        let description = value["description"].as_str().unwrap_or_default();
        assert!(
            description.contains(&format!("Contract {CONTRACT_VERSION}")),
            "{name} does not state the contract version"
        );
    }
}

#[test]
fn wit_parses_and_has_the_documented_shape() {
    let mut resolve = wit_parser::Resolve::default();
    let package = resolve
        .push_str("family-assistant.wit", WIT)
        .expect("WIT parses");
    let pkg = &resolve.packages[package];
    assert_eq!(pkg.name.to_string(), "family:assistant@0.1.0");
    let world = resolve.select_world(&[package], Some("plugin")).unwrap();
    let world = &resolve.worlds[world];

    let exports: BTreeSet<String> = world
        .exports
        .keys()
        .map(|k| resolve.name_world_key(k))
        .collect();
    let expected: BTreeSet<String> = [
        "render",
        "action",
        "handle-event",
        "intake",
        "summary",
        "report",
        "migrate",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(exports, expected);

    let imports: BTreeSet<String> = world
        .imports
        .keys()
        .map(|k| resolve.name_world_key(k))
        .collect();
    for service in [
        "store", "bus", "tasks", "notify", "decide", "peer", "web", "log", "files",
    ] {
        let name = format!("family:assistant/{service}@0.1.0");
        assert!(
            imports.contains(&name),
            "missing import {name}: {imports:?}"
        );
    }
}

fn collect_refs(value: &serde_yaml_ng::Value, out: &mut Vec<String>) {
    match value {
        serde_yaml_ng::Value::Mapping(map) => {
            for (k, v) in map {
                if k.as_str() == Some("$ref") {
                    out.push(v.as_str().unwrap().to_owned());
                }
                collect_refs(v, out);
            }
        }
        serde_yaml_ng::Value::Sequence(seq) => seq.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

fn pointer<'a>(mut value: &'a Value, pointer: &str) -> Option<&'a Value> {
    for part in pointer
        .trim_start_matches('/')
        .split('/')
        .filter(|p| !p.is_empty())
    {
        value = value.get(part)?;
    }
    Some(value)
}

#[test]
fn api_spec_references_resolve() {
    let text = fs::read_to_string(schemas_dir().join("api.openapi.yaml")).unwrap();
    let spec: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
    assert_eq!(spec["openapi"].as_str(), Some("3.1.0"));
    assert_eq!(spec["info"]["version"].as_str(), Some(CONTRACT_VERSION));
    let as_json: Value = serde_json::to_value(&spec).unwrap();

    let mut refs = Vec::new();
    collect_refs(&spec, &mut refs);
    assert!(refs.len() > 30);
    for r in refs {
        let (file, fragment) = r.split_once('#').unwrap_or((r.as_str(), ""));
        let target = if file.is_empty() {
            as_json.clone()
        } else {
            let text = fs::read_to_string(schemas_dir().join(file))
                .unwrap_or_else(|_| panic!("{r}: no file {file}"));
            serde_json::from_str(&text).unwrap()
        };
        assert!(pointer(&target, fragment).is_some(), "{r} does not resolve");
    }

    let paths = spec["paths"].as_mapping().unwrap();
    for route in [
        "/api/me",
        "/api/plugins",
        "/api/plugins/{plugin}/view/{view}",
        "/api/plugins/{plugin}/action/{action}",
        "/api/stream",
        "/api/files",
        "/api/admin/plugins/{plugin}/rollback",
        "/api/members/{member}/export",
        "/api/members/{member}/delete",
        "/api/google",
        "/api/google/connect",
        "/api/google/{feature}",
        "/api/hub",
        "/api/hub/enrol",
        "/api/hub/displays",
        "/api/hub/displays/{id}/revoke",
        "/api/reviews",
        "/api/reviews/periods",
        "/api/feed",
        "/api/feed/people",
        "/api/feed/notes",
        "/api/feed/{id}/cheer",
        "/api/feed/asks",
        "/api/feed/asks/{id}/approve",
        "/api/feed/asks/{id}/decline",
        "/api/feed/discovery",
        "/api/feed/discovery/{plugin}",
        "/api/plugins/{plugin}/view/{view}/feedback",
    ] {
        assert!(paths.contains_key(route), "missing {route}");
    }
}

/// Every route `fa-server` registers is in `api.openapi.yaml` (path
/// parameter names aside), so the spec cannot fall behind the code again.
#[test]
fn every_server_route_is_documented() {
    let text = fs::read_to_string(schemas_dir().join("api.openapi.yaml")).unwrap();
    let spec: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
    let shape = |path: &str| -> String {
        path.split('/')
            .map(|s| if s.starts_with('{') { "{}" } else { s })
            .collect::<Vec<_>>()
            .join("/")
    };
    let documented: Vec<String> = spec["paths"]
        .as_mapping()
        .unwrap()
        .keys()
        .map(|k| shape(k.as_str().unwrap()))
        .collect();
    let src = repo().join("crates/fa-server/src");
    let mut missing = Vec::new();
    let mut seen = 0;
    for entry in fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let code = fs::read_to_string(&path).unwrap();
        // Only the routes outside the file's test module.
        let code = code.split("#[cfg(test)]").next().unwrap_or("");
        let prefix = if path.ends_with("auth.rs") {
            "/auth"
        } else {
            "/api"
        };
        for part in code.split(".route(").skip(1) {
            let Some(route) = part
                .trim_start()
                .strip_prefix('"')
                .and_then(|r| r.split('"').next())
            else {
                continue;
            };
            seen += 1;
            let full = format!("{prefix}{route}");
            if !documented.contains(&shape(&full)) {
                missing.push(full);
            }
        }
    }
    assert!(seen > 60, "found only {seen} routes in fa-server");
    assert!(missing.is_empty(), "not in api.openapi.yaml: {missing:?}");
}
