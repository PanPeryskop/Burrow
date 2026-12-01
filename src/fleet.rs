#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub hosts: Vec<String>,
    pub output: String,
    pub ok: bool,
}

fn norm(s: &str) -> String {
    s.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string()
}

pub fn group(results: &[(String, String, bool)]) -> Vec<Group> {
    let mut out: Vec<Group> = vec![];
    for (host, text, ok) in results {
        let key = norm(text);
        match out.iter_mut().find(|g| norm(&g.output) == key && g.ok == *ok) {
            Some(g) => g.hosts.push(host.clone()),
            None => out.push(Group { hosts: vec![host.clone()], output: text.clone(), ok: *ok }),
        }
    }
    out.sort_by_key(|g| std::cmp::Reverse(g.hosts.len()));
    out
}

pub fn summary(groups: &[Group]) -> String {
    let total: usize = groups.iter().map(|g| g.hosts.len()).sum();
    match groups.len() {
        0 => String::new(),
        1 if total > 1 => format!("All {total} servers gave the same output"),
        1 => String::new(),
        n => format!("{total} servers, {n} different outputs: {}", groups.iter().map(|g| g.hosts.len().to_string()).collect::<Vec<_>>().join(" + ")),
    }
}

pub fn as_text(groups: &[Group]) -> String {
    let mut s = String::new();
    let head = summary(groups);
    if !head.is_empty() {
        s.push_str(&head);
        s.push_str("\n\n");
    }
    for g in groups {
        let who = g.hosts.join(", ");
        let note = if g.hosts.len() > 1 { format!(" ({} servers, same output)", g.hosts.len()) } else { String::new() };
        s.push_str(&format!("===== {who}{note} =====\n{}", g.output));
        if !g.output.ends_with('\n') {
            s.push('\n');
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_outputs_are_grouped() {
        let r = vec![
            ("a".to_string(), "ok\n".to_string(), true),
            ("b".to_string(), "ok".to_string(), true),
            ("c".to_string(), "disk full\n".to_string(), false),
            ("d".to_string(), "ok  \n".to_string(), true),
        ];
        let g = group(&r);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].hosts, ["a", "b", "d"]);
        assert_eq!(g[1].hosts, ["c"]);
        assert_eq!(summary(&g), "4 servers, 2 different outputs: 3 + 1");
        assert!(as_text(&g).contains("===== a, b, d (3 servers, same output) ====="));
        assert_eq!(summary(&group(&r[..2])), "All 2 servers gave the same output");
    }
}
