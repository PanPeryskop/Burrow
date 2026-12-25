use crate::job::{self, parse_human, SUDO};
use crate::model::{Host, Vault};
use crate::ssh::shell_quote as q;
use anyhow::{bail, Result};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub size: Option<u64>,
    pub used: bool,
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub name: String,
    pub file: String,
    pub services: Vec<(String, String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    pub images: Vec<Item>,
    pub volumes: Vec<Item>,
    pub cache: u64,
    pub projects: Vec<Project>,
}

const FIND: &str = "D='docker'; docker ps >/dev/null 2>&1 || D=\"$S docker\"; ";

const LIST: &str = r#"$D system df -v --format '{{json .}}' && echo __projects__ && $D ps -a --filter label=com.docker.compose.project --format '{{.Label "com.docker.compose.project"}}|{{.Label "com.docker.compose.service"}}|{{.Names}}|{{.Status}}|{{.Label "com.docker.compose.project.config_files"}}'"#;

pub fn parse(out: &str) -> Result<Data> {
    let (json, projects) = out.split_once("__projects__").unwrap_or((out, ""));
    let v: Value = serde_json::from_str(json.trim())?;
    let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
    let text = |x: &Value, key: &str| x[key].as_str().unwrap_or("").to_string();
    let size = |x: &Value| parse_human(x["Size"].as_str().unwrap_or(""));
    let mut images: Vec<Item> = list("Images")
        .iter()
        .map(|x| {
            let (repo, tag) = (text(x, "Repository"), text(x, "Tag"));
            let id = text(x, "ID");
            let name = match (repo.as_str(), tag.as_str()) {
                ("<none>" | "", _) => format!("no name ({})", id.trim_start_matches("sha256:").chars().take(12).collect::<String>()),
                (r, "<none>" | "") => r.to_string(),
                (r, t) => format!("{r}:{t}"),
            };
            Item { used: x["Containers"].as_str().and_then(|c| c.parse::<i64>().ok()).unwrap_or(0) > 0, size: size(x), about: format!("made {}", text(x, "CreatedSince")), id, name }
        })
        .collect();
    let mut volumes: Vec<Item> = list("Volumes")
        .iter()
        .map(|x| Item { id: text(x, "Name"), name: text(x, "Name"), size: size(x), used: x["Links"].as_str().and_then(|c| c.parse::<i64>().ok()).unwrap_or(1) > 0, about: text(x, "Driver") })
        .collect();
    for l in [&mut images, &mut volumes] {
        l.sort_by(|a, b| b.size.cmp(&a.size).then(a.name.cmp(&b.name)));
    }
    let cache = list("BuildCache").iter().filter_map(size).sum();
    let mut found: Vec<Project> = vec![];
    for line in projects.lines() {
        let p: Vec<&str> = line.trim().splitn(5, '|').collect();
        let [name, service, container, status, file] = p.as_slice() else { continue };
        let row = (service.to_string(), container.to_string(), status.to_string());
        match found.iter_mut().find(|p| p.name == *name) {
            Some(p) => p.services.push(row),
            None => found.push(Project { name: name.to_string(), file: file.split(',').next().unwrap_or("").to_string(), services: vec![row] }),
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Data { images, volumes, cache, projects: found })
}

pub async fn list(host: &Host, vault: &Vault) -> Result<Data> {
    let r = job::sh(host, vault, &format!("{SUDO}{FIND}{LIST}"), 90).await?;
    if r.exit_code != Some(0) {
        let e = r.stderr.trim();
        if e.contains("permission denied") || e.contains("password is required") {
            bail!("Docker on this server needs root or the docker group.");
        }
        bail!("{}", if e.is_empty() { "Docker did not answer." } else { e });
    }
    parse(&r.stdout)
}

pub async fn run(host: &Host, vault: &Vault, cmd: &str) -> Result<String> {
    job::sh_ok(host, vault, &format!("{SUDO}{FIND}{cmd}"), 300).await
}

pub async fn compose_file(host: &Host, vault: &Vault, path: &str) -> Result<String> {
    job::sh_ok(host, vault, &format!("{SUDO}f={}; if [ -r \"$f\" ]; then head -c 1000000 \"$f\"; else $S head -c 1000000 \"$f\"; fi", q(path)), 30).await
}

pub fn shell_cmd(container: &str) -> String {
    format!("$(docker ps >/dev/null 2>&1 || echo sudo) docker exec -it {} sh -c 'command -v bash >/dev/null && exec bash || exec sh'", q(container))
}

pub fn remove_image(i: &Item) -> String {
    let by_name = !i.name.starts_with("no name (");
    format!("$D image rm {}", q(if by_name { &i.name } else { &i.id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_docker_keeps() {
        let out = r#"{"Images":[{"Containers":"0","CreatedSince":"2 days ago","ID":"sha256:ec3254093e206fe77e","Repository":"<none>","Size":"3.33MB","Tag":"<none>"},{"Containers":"1","ID":"sha256:0a","Repository":"redis","Size":"130MB","Tag":"7","CreatedSince":"1 hour ago"}],"Containers":[],"Volumes":[{"Driver":"local","Links":"0","Name":"old","Size":"1.5GB"},{"Driver":"nfs","Links":"1","Name":"far","Size":"N/A"}],"BuildCache":[{"Size":"10MB"},{"Size":"5MB"}]}
    __projects__
    shop|web|shop-web-1|Up 2 hours|/srv/shop/compose.yml,/srv/shop/extra.yml
    shop|db|shop-db-1|Exited (1) 3 minutes ago|/srv/shop/compose.yml,/srv/shop/extra.yml
    "#;
        let d = parse(out).unwrap();
        assert_eq!(d.images.iter().map(|i| (i.name.as_str(), i.used)).collect::<Vec<_>>(), [("redis:7", true), ("no name (ec3254093e20)", false)]);
        assert_eq!(remove_image(&d.images[0]), "$D image rm 'redis:7'");
        assert_eq!(remove_image(&d.images[1]), "$D image rm 'sha256:ec3254093e206fe77e'");
        assert_eq!((d.volumes[0].name.as_str(), d.volumes[0].size, d.volumes[1].size, d.cache), ("old", Some(1_500_000_000), None, 15_000_000));
        assert_eq!((d.projects.len(), d.projects[0].services.len(), d.projects[0].file.as_str()), (1, 2, "/srv/shop/compose.yml"));
        assert!(parse("permission denied").is_err());
        assert!(shell_cmd("it's").contains(r"'it'\''s'"));
    }
}
