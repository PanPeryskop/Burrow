use crate::deploy::{self, Session};
use crate::model::{AppDef, Host, Vault};
use crate::ssh::{self, shell_quote as q};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

pub type Sums = BTreeMap<String, String>;

pub fn sums(files: &[(String, PathBuf)]) -> Result<Sums> {
    use sha2::Digest;
    let mut out = Sums::new();
    for (rel, path) in files {
        let mut h = sha2::Sha256::new();
        std::io::copy(&mut std::fs::File::open(path).map_err(|e| anyhow::anyhow!("Cannot read {rel}: {e}"))?, &mut h)?;
        out.insert(rel.clone(), h.finalize().iter().map(|b| format!("{b:02x}")).collect());
    }
    Ok(out)
}

pub fn to_text(sums: &Sums) -> String {
    sums.iter().filter(|(p, _)| !p.contains(['\n', '\\'])).map(|(p, h)| format!("{h}  {p}\n")).collect()
}

fn parse(text: &str) -> Sums {
    text.lines().filter_map(|l| l.split_once("  ")).filter(|(h, _)| h.len() == 64).map(|(h, p)| (p.to_string(), h.to_string())).collect()
}

fn packages(name: &str, text: &str) -> BTreeMap<String, String> {
    if name == "package.json" {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        return ["dependencies", "devDependencies"].iter().filter_map(|k| v[*k].as_object()).flatten().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect();
    }
    let line = |l: &str| {
        let l = l.split('#').next().unwrap_or("").trim().to_string();
        let end = l.find(|c: char| "=<>~![; ".contains(c)).unwrap_or(l.len());
        (!l.is_empty() && !l.starts_with('-')).then(|| (l[..end].to_lowercase(), l[end..].trim().to_string()))
    };
    text.lines().filter_map(line).collect()
}

pub fn package_changes(name: &str, old: &str, new: &str) -> Vec<String> {
    let (old, new) = (packages(name, old), packages(name, new));
    let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    names
        .into_iter()
        .filter_map(|n| match (old.get(n), new.get(n)) {
            (None, Some(v)) => Some(format!("new: {n} {v}").trim().to_string()),
            (Some(_), None) => Some(format!("removed: {n}")),
            (Some(a), Some(b)) if a != b => Some(format!("{n}: {a} -> {b}")),
            _ => None,
        })
        .collect()
}

#[derive(Debug, Default, PartialEq)]
pub struct Diff {
    pub new: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

pub fn diff(old: &Sums, new: &Sums) -> Diff {
    Diff {
        new: new.keys().filter(|p| !old.contains_key(*p)).cloned().collect(),
        changed: new.iter().filter(|(p, h)| old.get(*p).is_some_and(|o| o != *h)).map(|(p, _)| p.clone()).collect(),
        removed: old.keys().filter(|p| !new.contains_key(*p)).cloned().collect(),
    }
}

async fn running(s: &Session, base: &str, sent: &Sums) -> Result<(Sums, bool)> {
    let current = format!("{base}/current");
    let saved = deploy::run(&s.h, &format!("cat {} 2>/dev/null", q(&format!("{current}/.burrow/files"))), 60).await?.stdout;
    if !saved.is_empty() {
        return Ok((parse(&saved), true));
    }
    let names: String = sent.keys().map(|n| format!("{n}\0")).collect();
    let r = ssh::exec(&s.h, &format!("cd -- {} && xargs -0 sha256sum -- 2>/dev/null", q(&current)), Duration::from_secs(300), Some(names.as_bytes())).await?;
    if r.timed_out {
        bail!("Reading the running version took too long");
    }
    Ok((parse(&r.stdout), false))
}

pub async fn changes(host: &Host, vault: &Vault, app: &AppDef) -> Result<Value> {
    let source = crate::branches::source(app).await?;
    let files = deploy::collect_files(source.path())?;
    let new = {
        let files = files.clone();
        tokio::task::spawn_blocking(move || sums(&files)).await??
    };
    let s = deploy::open(host, vault).await?;
    let base = deploy::base_dir(app, &s.home);
    let release = deploy::run(&s.h, &format!("readlink {} 2>/dev/null || true", q(&format!("{base}/current"))), 20).await?.stdout.trim().rsplit('/').next().unwrap_or("").to_string();
    if release.is_empty() {
        return Ok(json!({"first_deploy": true, "files": new.len()}));
    }
    let (old, complete) = running(&s, &base, &new).await?;
    let d = diff(&old, &new);
    let mut deps = vec![];
    for name in ["package.json", "requirements.txt"] {
        if d.changed.iter().any(|c| c == name) {
            let before = deploy::run(&s.h, &format!("cat {}", q(&format!("{base}/current/{name}"))), 20).await?.stdout;
            let after = files.iter().find(|f| f.0 == name).and_then(|f| std::fs::read_to_string(&f.1).ok()).unwrap_or_default();
            deps.extend(package_changes(name, &before, &after));
        }
    }
    let mut v = json!({"running_release": release, "new": d.new, "changed": d.changed, "removed": d.removed, "packages": deps, "unchanged": new.len() - d.new.len() - d.changed.len()});
    if !complete {
        v["note"] = json!("The running version was deployed by an older Burrow, so files you deleted since then are not listed.");
    }
    Ok(v)
}

pub fn describe(v: &Value) -> Vec<String> {
    if v["first_deploy"] == json!(true) {
        return vec![format!("This app is not on the server yet. All {} files will be sent.", v["files"])];
    }
    let list = |k: &str| -> Vec<&str> { v[k].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect() };
    let (new, changed, removed, packages) = (list("new"), list("changed"), list("removed"), list("packages"));
    let release = v["running_release"].as_str().unwrap_or("?");
    let mut out = if new.is_empty() && changed.is_empty() && removed.is_empty() {
        vec![format!("No changes. The server runs the same files (release {release}).")]
    } else {
        vec![format!("Compared with release {release}: {} changed, {} new, {} removed, {} the same", changed.len(), new.len(), removed.len(), v["unchanged"])]
    };
    for (title, all) in [("Packages", packages), ("Changed", changed), ("New", new), ("Removed", removed)] {
        if all.is_empty() {
            continue;
        }
        out.push(format!("> {title} ({})", all.len()));
        out.extend(all.iter().take(40).map(|f| format!("  {f}")));
        if all.len() > 40 {
            out.push(format!("  and {} more", all.len() - 40));
        }
    }
    out.extend(v["note"].as_str().map(String::from));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_what_a_deploy_would_change() {
        let sums = |l: &[(&str, char)]| -> Sums { l.iter().map(|(p, c)| (p.to_string(), c.to_string().repeat(64))).collect() };
        let (old, new) = (sums(&[("a", 'a'), ("b c", 'b'), ("gone", 'c')]), sums(&[("a", 'a'), ("b c", 'd'), ("fresh", 'e')]));
        assert_eq!(parse(&to_text(&old)), old);
        assert_eq!(diff(&old, &new), Diff { new: vec!["fresh".into()], changed: vec!["b c".into()], removed: vec!["gone".into()] });
        let text = describe(&json!({"running_release": "r1", "new": ["fresh"], "changed": ["b c"], "removed": [], "packages": ["new: vite ^5"], "unchanged": 1})).join("\n");
        assert!(text.starts_with("Compared with release r1: 1 changed, 1 new, 0 removed, 1 the same") && text.contains("> Packages (1)\n  new: vite ^5"), "{text}");
    }

    #[test]
    fn package_lists_are_compared() {
        let old = r#"{"dependencies":{"express":"^4","left":"1"},"devDependencies":{"vite":"4"}}"#;
        let new = r#"{"dependencies":{"express":"^5","zod":"3"},"devDependencies":{"vite":"4"}}"#;
        assert_eq!(package_changes("package.json", old, new), ["express: ^4 -> ^5", "removed: left", "new: zod 3"]);
        assert_eq!(package_changes("requirements.txt", "Flask==2\n# x\n-r base.txt\n", "flask==3\nuvicorn[standard]>=0.2\n"), ["flask: ==2 -> ==3", "new: uvicorn [standard]>=0.2"]);
    }
}
