use crate::bundle::{self, Part};
use crate::model::Vault;
use serde_json::Value;

const VAULT: &str = include_str!("../tests/fixtures/0.7.3/vault.json");
const COMMANDS: &str = include_str!("../tests/fixtures/0.7.3/commands.dat");
const EXPORT: &[u8] = include_bytes!("../tests/fixtures/0.7.3/export.burrow");
const PASSWORD: &str = "fixture password";

fn lost(old: &Value, new: &Value, at: String, out: &mut Vec<String>) {
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in a {
                match b.get(k) {
                    Some(n) => lost(v, n, format!("{at}/{k}"), out),
                    None => out.push(format!("{at}/{k} is gone")),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a.iter().zip(b).enumerate().for_each(|(i, (a, b))| lost(a, b, format!("{at}/{i}"), out)),
        _ if old == new => {}
        _ => out.push(format!("{at}: {old} became {new}")),
    }
}

fn compare(old: &Value, new: &Value) {
    let mut out = vec![];
    lost(old, new, String::new(), &mut out);
    assert!(out.is_empty(), "{out:#?}");
}

#[test]
fn a_vault_from_0_7_3_keeps_every_field() {
    let old: Value = serde_json::from_str(VAULT).unwrap();
    for part in ["hosts", "keys", "snippets", "forwards", "known_hosts", "history", "apps", "backups"] {
        assert!(!old[part].as_array().unwrap().is_empty(), "{part}");
    }
    let v: Vault = serde_json::from_str(VAULT).unwrap();
    let saved = serde_json::to_string_pretty(&v).unwrap();
    compare(&old, &serde_json::from_str(&saved).unwrap());
    let again: Vault = serde_json::from_str(&saved).unwrap();
    assert!(again == v);
    assert!(!v.settings.agent.confirm_chosen);
}

#[test]
fn saved_commands_from_0_7_3_open() {
    let old: Value = serde_json::from_str(COMMANDS).unwrap();
    let list: Vec<crate::cmd_history::Entry> = serde_json::from_str(COMMANDS).unwrap();
    compare(&old, &serde_json::to_value(list).unwrap());
}

#[test]
fn an_export_from_0_7_3_imports_without_losses() {
    assert!(bundle::open(EXPORT, "another password").is_err());
    let c = bundle::open(EXPORT, PASSWORD).unwrap();
    assert_eq!(c.app_version, "0.7.3");
    let scans = c.scans.clone().unwrap();
    let change = c.changes.clone().unwrap().remove(0);
    let parts: std::collections::HashSet<Part> = Part::ALL.into_iter().filter(|p| !matches!(p, Part::Scans | Part::Changes | Part::AgentLog)).collect();
    let mut v = Vault::default();
    v.settings.last_seen_version = "0.7.3".into();
    bundle::apply(&mut v, c, &parts, true).unwrap();
    let mut old: Value = serde_json::from_str(VAULT).unwrap();
    old.as_object_mut().unwrap().remove("backups");
    compare(&old, &serde_json::to_value(&v).unwrap());
    assert_eq!(scans["h1"].len(), 1);
    assert_eq!(scans["h1"][0].services.len(), 1);
    assert_eq!(change.session.client, "Claude Code");
    assert_eq!(change.session.changes[0].steps.len(), 2);
    assert_eq!(change.blobs.len(), 1);
}
