use crate::backup::Found;
use crate::job::{self, Job, SUDO};
use crate::model::{BackupKind, Host, Vault};
use crate::ssh::shell_quote as q;
use anyhow::{bail, Result};

pub const PAGE: usize = 100;

pub const MOST: usize = 1000;

pub const WIDEST: usize = 48;

const NULL: &str = "\u{1}";

const CUT: &str = "\n[output cut at ";

pub type Cell = Option<String>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub head: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub view: bool,
    pub size: u64,
}

impl Table {
    pub fn label(&self) -> String {
        if self.schema.is_empty() || self.schema == "public" {
            self.name.clone()
        } else {
            format!("{}.{}", self.schema, self.name)
        }
    }
}

pub struct View {
    pub host: Host,
    pub db: Found,
    pub tables: Job<Vec<Table>>,
    pub filter: String,
    pub table: Option<Table>,
    pub sort: Option<(String, bool)>,
    pub page: usize,
    pub sql: String,
    pub rows: Job<Rows>,
    pub export: Job<Rows>,
}

pub fn mysql(f: &Found) -> bool {
    f.kind == BackupKind::Mysql
}

fn name(f: &Found, s: &str) -> String {
    let c = if mysql(f) { '`' } else { '"' };
    format!("{c}{}{c}", s.replace(c, &format!("{c}{c}")))
}

pub fn table_sql(f: &Found, t: &Table, sort: Option<&(String, bool)>) -> String {
    let from = if t.schema.is_empty() { name(f, &t.name) } else { format!("{}.{}", name(f, &t.schema), name(f, &t.name)) };
    let order = sort.map(|(c, down)| format!(" ORDER BY {}{}", name(f, c), if *down { " DESC" } else { "" })).unwrap_or_default();
    format!("SELECT * FROM {from}{order}")
}

pub fn check(sql: &str, backslash: bool) -> Result<String> {
    let sql = sql.trim().trim_end_matches(';').trim();
    let first = sql.trim_start_matches(['(', ' ', '\n']).split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("").to_uppercase();
    if !["SELECT", "WITH", "SHOW", "EXPLAIN", "DESCRIBE", "DESC", "TABLE", "VALUES"].contains(&first.as_str()) {
        bail!("Only reading is possible here. Start with SELECT, WITH, SHOW or EXPLAIN. To change data, open the database in a terminal.");
    }
    let mut bare = String::new();
    let mut quote: Option<char> = None;
    let mut chars = sql.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(_) if c == '\\' && backslash => {
                chars.next();
            }
            Some(open) if c == open => quote = None,
            Some('\'') => {}
            Some('"') if backslash => {}
            Some(_) => bare.push(c),
            None if matches!(c, '\'' | '"' | '`') => quote = Some(c),
            None if c == ';' => bail!("Run one question at a time, without ; in the middle."),
            None if c == '\\' => bail!("Commands that start with \\ do not work here."),
            None => bare.push(c),
        }
    }
    only_reads(&bare)?;
    Ok(sql.to_string())
}

const SERVER_FUNCTIONS: [&str; 19] = [
    "PG_TERMINATE_BACKEND", "PG_CANCEL_BACKEND", "PG_RELOAD_CONF", "PG_ROTATE_LOGFILE", "PG_PROMOTE", "PG_SWITCH_WAL", "PG_READ_FILE", "PG_READ_BINARY_FILE", "PG_LS_DIR", "PG_STAT_FILE", "PG_DROP_REPLICATION_SLOT", "PG_CREATE_RESTORE_POINT", "SET_CONFIG", "LO_IMPORT",
    "LO_EXPORT", "LOAD_FILE", "SYS_EXEC", "SYS_EVAL", "KILL",
];

fn only_reads(bare: &str) -> Result<()> {
    if bare.contains("/*!") || bare.contains("/*M!") {
        bail!("Comments that start with /*! do not work here.");
    }
    let mut plain = String::new();
    let mut rest = bare;
    while let Some(i) = rest.find("/*") {
        plain.push_str(&rest[..i]);
        plain.push(' ');
        rest = rest[i..].find("*/").map_or("", |j| &rest[i + j + 2..]);
    }
    plain.push_str(rest);
    let words: Vec<String> = plain.replace('(', " ( ").to_uppercase().split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | ')')).filter(|w| !w.is_empty()).map(String::from).collect();
    for w in words.windows(2) {
        if w[0] == "INTO" && matches!(w[1].as_str(), "OUTFILE" | "DUMPFILE") {
            bail!("Only reading is possible here. This would write a file on the server.");
        }
        if w[1] == "(" && (SERVER_FUNCTIONS.contains(&w[0].as_str()) || w[0].starts_with("DBLINK")) {
            bail!("Only reading is possible here. {} can change the server or read its files. Use a terminal for that.", w[0].to_lowercase());
        }
    }
    Ok(())
}

pub fn command(f: &Found, sql: &str) -> String {
    let limited = format!("SET SESSION /*!50708 MAX_EXECUTION_TIME=25000, */ /*M!100101 max_statement_time=25, */ wait_timeout=600; {sql}");
    let sql = if mysql(f) { limited.as_str() } else { sql };
    let pg_options = "-c default_transaction_read_only=on -c statement_timeout=25000";
    let pg = format!("-X --csv -v ON_ERROR_STOP=1 -v FETCH_COUNT=500 -P {}", q(&format!("null={NULL}")));
    let my = "--batch --default-character-set=utf8mb4 --init-command=\"SET SESSION TRANSACTION READ ONLY\"";
    match (mysql(f), f.container.is_empty()) {
        (false, true) => format!("{SUDO}cd /; if [ \"$(id -u)\" = 0 ]; then R='runuser -u postgres --'; else R='sudo -n -u postgres'; fi; $R env PGOPTIONS={} psql {pg} -d {} -c {}", q(pg_options), q(&f.db), q(sql)),
        (true, true) => format!("{SUDO}$S mysql {my} -D {} -e {}", q(&f.db), q(sql)),
        (false, false) => {
            let inner = format!("exec psql -U \"${{POSTGRES_USER:-postgres}}\" {pg} -d \"$BURROW_DB\" -c \"$BURROW_SQL\"");
            format!("{SUDO}$S docker exec -e PGOPTIONS={} -e BURROW_DB={} -e BURROW_SQL={} {} sh -c {}", q(pg_options), q(&f.db), q(sql), q(&f.container), q(&inner))
        }
        (true, false) => {
            let inner = format!("export MYSQL_PWD=\"${{MYSQL_ROOT_PASSWORD:-$MARIADB_ROOT_PASSWORD}}\"; exec \"$(command -v mysql || command -v mariadb)\" -uroot {my} -D \"$BURROW_DB\" -e \"$BURROW_SQL\"");
            format!("{SUDO}$S docker exec -e BURROW_DB={} -e BURROW_SQL={} {} sh -c {}", q(&f.db), q(sql), q(&f.container), q(&inner))
        }
    }
}

fn unescape(s: &str) -> Cell {
    if s == "NULL" {
        return None;
    }
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('0') => '\0',
                Some(c) => c,
                None => '\\',
            }),
            c => out.push(c),
        }
    }
    Some(out)
}

pub fn parse(out: &str, mysql: bool) -> Rows {
    let (text, cut) = match out.rfind(CUT) {
        Some(i) => (&out[..i], true),
        None => (out, false),
    };
    let mut all: Vec<Vec<Cell>> = if mysql {
        text.lines().map(|l| l.split('\t').map(unescape).collect()).collect()
    } else {
        crate::preview::split_csv(text, ',').into_iter().map(|r| r.into_iter().map(|c| (c != NULL).then_some(c)).collect()).collect()
    };
    if cut {
        all.pop();
    }
    if all.is_empty() {
        return Rows::default();
    }
    let head = all.remove(0).into_iter().map(|c| c.unwrap_or("NULL".into())).collect();
    Rows { head, rows: all, cut }
}

pub async fn ask(host: &Host, vault: &Vault, f: &Found, sql: &str) -> Result<Rows> {
    let r = job::sh(host, vault, &command(f, sql), 40).await?;
    if r.exit_code != Some(0) {
        let e = r.stderr.lines().find_map(|l| l.find("ERROR").map(|i| l[i..].to_string())).unwrap_or_else(|| r.stderr.trim().to_string());
        bail!("{}", if e.is_empty() { "The database gave no answer.".into() } else { e });
    }
    Ok(parse(&r.stdout, mysql(f)))
}

const PG_TABLES: &str = "select n.nspname, c.relname, c.relkind in ('v','m'), pg_total_relation_size(c.oid) from pg_class c join pg_namespace n on n.oid = c.relnamespace where c.relkind in ('r','p','v','m','f') and n.nspname <> 'information_schema' and n.nspname not like 'pg\\_%' order by n.nspname <> 'public', 1, 2";

const MY_TABLES: &str = "select '', table_name, table_type <> 'BASE TABLE', coalesce(data_length + index_length, 0) from information_schema.tables where table_schema = database() order by 2";

pub async fn tables(host: &Host, vault: &Vault, f: &Found) -> Result<Vec<Table>> {
    let r = ask(host, vault, f, if mysql(f) { MY_TABLES } else { PG_TABLES }).await?;
    Ok(r.rows
        .into_iter()
        .filter_map(|r| {
            let [schema, name, view, size] = <[Cell; 4]>::try_from(r).ok()?;
            Some(Table { schema: schema.unwrap_or_default(), name: name?, view: matches!(view.as_deref(), Some("t" | "1")), size: size.and_then(|s| s.parse().ok()).unwrap_or(0) })
        })
        .collect())
}

pub fn to_csv(r: &Rows) -> String {
    let cell = |s: &str| if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let line = |cells: Vec<String>| cells.join(",") + "\r\n";
    let mut out = line(r.head.iter().map(|h| cell(h)).collect());
    for row in &r.rows {
        out += &line(row.iter().map(|c| c.as_deref().map(cell).unwrap_or_default()).collect());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_questions_are_allowed() {
        assert_eq!(check(" select ';' ; ", false).unwrap(), "select ';'");
        assert!(check("(select 1) union (select 2)", false).is_ok() && check("with a as (select 1) select * from a", false).is_ok());
        for bad in ["delete from t", "", "select 1; delete from t", "\\! id", "select 1 \\! id", "update t set a = 1", "select '\\'; drop table t"] {
            assert!(check(bad, false).is_err(), "{bad}");
        }
        assert!(check(r"select 'it\'s; fine'", true).is_ok());
    }

    #[test]
    fn answers_are_read() {
        let pg = parse("a,b,c;d\n1,\u{1},\"x,\ny\"\n2,,\"\"\"q\"\"\"\n", false);
        assert_eq!(pg.head, ["a", "b", "c;d"]);
        assert_eq!(pg.rows, [vec![Some("1".into()), None, Some("x,\ny".into())], vec![Some("2".into()), Some(String::new()), Some("\"q\"".into())]]);
        assert_eq!(to_csv(&pg), "a,b,c;d\r\n1,,\"x,\ny\"\r\n2,,\"\"\"q\"\"\"\r\n");
        let my = parse("a\tb\n1\tx\\ty\\nz\n2\tNULL\n", true);
        assert_eq!(my.rows, [vec![Some("1".into()), Some("x\ty\nz".into())], vec![Some("2".into()), None]]);
        assert!(parse("a\n1\n2\n[output cut at 16 MB]", true).cut && parse("", false) == Rows::default());
    }

    #[test]
    fn names_are_quoted() {
        let pg = Found { kind: BackupKind::Postgres, container: String::new(), db: "it's".into() };
        let t = Table { schema: "my\"s".into(), name: "T".into(), view: false, size: 0 };
        assert_eq!(table_sql(&pg, &t, Some(&("a b".into(), true))), "SELECT * FROM \"my\"\"s\".\"T\" ORDER BY \"a b\" DESC");
        assert!(command(&pg, "select 1").contains(r"-d 'it'\''s'") && command(&pg, "select 1").contains("default_transaction_read_only=on"));
        let my = Found { kind: BackupKind::Mysql, container: "db".into(), db: "x".into() };
        assert_eq!(table_sql(&my, &Table { schema: String::new(), name: "a`b".into(), view: false, size: 0 }, None), "SELECT * FROM `a``b`");
        assert!(command(&my, "select 1").contains("READ ONLY"));
    }

    #[test]
    fn reading_only_blocks_files_and_server_functions() {
        for bad in ["select * from t into outfile '/tmp/x'", "SELECT a INTO  DUMPFILE '/tmp/x' FROM t", "select pg_terminate_backend(12)", "select PG_CANCEL_BACKEND (12)", "select lo_export(1, '/tmp/x')", "select pg_read_file('/etc/passwd')", "select load_file('/etc/passwd')", "select pg_reload_conf()", "select dblink_exec('x', 'drop table t')", "with a as (select 1) select sys_exec('id')"] {
            assert!(check(bad, false).is_err(), "{bad}");
        }
        for ok in ["select 'into outfile'", "select outfile from t", "select pg_size_pretty(1)", "select load_file_count from t"] {
            assert!(check(ok, false).is_ok(), "{ok}");
        }
    }

    #[test]
    fn mysql_questions_have_a_time_limit() {
        for container in ["", "db"] {
            let c = command(&Found { kind: BackupKind::Mysql, db: "shop".into(), container: container.into() }, "select 1");
            assert!(c.contains("MAX_EXECUTION_TIME=25000") && c.contains("max_statement_time=25"), "{c}");
        }
    }
}
