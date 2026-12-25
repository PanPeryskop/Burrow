pub const SECRET_RULES: &[&str] = &[
    r#"(?i)((?:[a-z0-9_.\-]*(?:password|passwd|passphrase|passwort|haslo|pwd|secret|token|credential|api[_-]?key|access[_-]?key|private[_-]?key|encryption[_-]?key|auth[_-]?key)[a-z0-9_\-]*|[a-z0-9_]*(?:_pass|_pw|requirepass|masterauth))["']?\s*(?:=>|[:=])\s*)("(?:[^"\\]|\\.)*"|'[^']*'|[^\s"',;&|]+)"#,
    r#"(?i)(\bauthorization["']?\s*[:=]?\s*["']?(?:(?:bearer|basic|token|digest)\s+)?)([^\s"']+)"#,
    r#"(?i)(\bbearer\s+)([a-z0-9._~+/=\-]{6,})"#,
    r#"([a-zA-Z][a-zA-Z0-9+.\-]*://[^\s/:@"']*:)([^\s@/"']+)(@)"#,
    r#"(?i)(\s--?(?:password|passwd|pass|passphrase|secret|token|api-?key|auth|access-token|secret-key|requirepass)[=\s]\s*)("(?:[^"\\]|\\.)*"|'[^']*'|[^\s"';&|]+)"#,
    r#"(\bsshpass\s+-p\s*)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\b(?:mysql|mysqldump|mysqladmin|mysqlimport|mariadb|mariadb-dump|mariadb-admin)\b[^|;&]*?\s-p)("[^"]*"|'[^']*'|[^\s"'][^\s]*)"#,
    r#"(\bredis-cli\b[^|;&]*?\s-a\s*)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\b(?:curl|http|https|wget)\b[^|;&]*?\s(?:-u|--user|-a|--auth|--proxy-user)[=\s]\s*["']?[^\s:"']+:)([^\s"']+)"#,
    r#"(\bhtpasswd\s+(?:-\S+\s+)*-\w*b\w*\s+(?:-\S+\s+)*(?:\S+\s+)?\S+\s+)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\b(?:echo|printf)\s+(?:-\w+\s+)*)("[^"]*"|'[^']*'|[^\s|]+)(\s*\|\s*(?:sudo\s+)?(?:chpasswd|passwd|sudo\s+-S|docker\s+login|podman\s+login|gh\s+auth|cryptsetup))"#,
    r#"(?i)(\bidentified\s+(?:with\s+\S+\s+)?by\s+)("[^"]*"|'[^']*')"#,
    r#"(?i)(\b(?:with\s+)?password\s+)("[^"]+"|'[^']+')"#,
    r#"(\b(?:docker|podman)\s+login\b[^|;&]*?\s-p\s*)("[^"]*"|'[^']*'|\S+)"#,
    r#"(\bpass:)([^\s"']+)"#,
    r#"(?i)([?&](?:key|sig|signature|code|auth|sv|token)=)([^\s&"']+)"#,
];

pub fn secret_rules() -> &'static [regex_lite::Regex] {
    static RULES: std::sync::OnceLock<Vec<regex_lite::Regex>> = std::sync::OnceLock::new();
    RULES.get_or_init(|| SECRET_RULES.iter().filter_map(|r| regex_lite::Regex::new(r).ok()).collect())
}

const SECRET_PREFIXES: &[&str] = &["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-", "sk-", "sk_live_", "sk_test_", "rk_live_", "xoxb-", "xoxp-", "xoxa-", "AKIA", "ASIA", "AIza", "eyJ"];

fn looks_secret_word(w: &str) -> bool {
    let core = w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
    core.len() >= 16 && SECRET_PREFIXES.iter().any(|p| core.starts_with(p))
}

fn redact_line(line: &str) -> String {
    let mut text = line.to_string();
    for rule in secret_rules() {
        text = rule
            .replace_all(&text, |c: &regex_lite::Captures| {
                let after = c.get(3).map_or("", |m| m.as_str());
                format!("{}[hidden]{after}", &c[1])
            })
            .into_owned();
    }
    let mut out = String::new();
    let mut piece = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() || matches!(ch, '/' | '@' | ':' | '=' | '?' | '&' | ',' | ';' | '"' | '\'' | '(' | ')') {
            out.push_str(if looks_secret_word(&piece) { "[hidden]" } else { &piece });
            piece.clear();
            out.push(ch);
        } else {
            piece.push(ch);
        }
    }
    out.push_str(if looks_secret_word(&piece) { "[hidden]" } else { &piece });
    out
}

pub fn redact(text: &str) -> String {
    let mut out = vec![];
    let mut in_key = false;
    for line in text.lines() {
        if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
            in_key = true;
            out.push("[private key hidden]".to_string());
            continue;
        }
        if in_key {
            if line.contains("-----END") {
                in_key = false;
            }
            continue;
        }
        out.push(redact_line(line));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_secrets() {
        let r = redact("export DB_PASSWORD=hunter2 && echo ok");
        assert!(!r.contains("hunter2") && r.contains("echo ok"), "{r}");
        let r = redact("Authorization: Bearer abc.def.ghi");
        assert!(!r.contains("abc.def.ghi"), "{r}");
        let r = redact("token: \"s3cr3t-value\"");
        assert!(!r.contains("s3cr3t-value"), "{r}");
        let r = redact("git clone https://ghp_abcdefghijklmnopqrstuvwxyz0123@github.com/x");
        assert!(!r.contains("ghp_abcdefghijklmnop"), "{r}");
        let r = redact("a\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nb");
        assert_eq!(r, "a\n[private key hidden]\nb");
        assert_eq!(redact("ls -la /var/www"), "ls -la /var/www");
        assert_eq!(redact("password reset done"), "password reset done");
    }

    #[test]
    fn hides_every_kind_of_secret() {
        assert_eq!(secret_rules().len(), SECRET_RULES.len());
        for line in [
            "DB_PASS=hunter2 node app.js",
            "mysql -u root -phunter2 shop",
            "mysqldump --password=hunter2 shop",
            "psql postgres://app:hunter2@db.local/shop",
            "curl -u admin:hunter2 https://x.example",
            "myapp --password hunter2",
            "sshpass -p hunter2 ssh root@web",
            "sshpass -p 'hunter2' ssh root@web",
            "API_TOKEN=first SECRET_KEY=hunter2",
            "redis-cli -h db -a hunter2 ping",
            "export PASSWORD=\"my hunter2 phrase\"",
            "echo 'bob:hunter2' | sudo chpasswd",
            "echo hunter2 | sudo -S id",
            "htpasswd -cb /etc/x bob hunter2",
            "CREATE USER 'bob' IDENTIFIED BY 'hunter2'",
            "ALTER USER app WITH PASSWORD 'hunter2'",
            "docker login -u bob -p hunter2 ghcr.io",
            "requirepass: hunter2",
            "{\"client_secret\": \"hunter2\"}",
        ] {
            let r = redact(line);
            assert!(!r.contains("hunter2"), "{line} -> {r}");
        }
        for line in ["ls -la /var/www", "ssh -p 2222 root@web", "mkdir -p /srv/app", "docker run -p 80:80 nginx", "curl https://example.com:8443/a", "tar -xzf a.tar.gz && echo done", "mysql -u root -p shop"] {
            assert_eq!(redact(line), line);
        }
    }
}
