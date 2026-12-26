use crate::app::{App, Page, SnipThen, SnippetAsk};
use crate::model::{self, Host, PortForward, Snippet, Vault};
use crate::pages::SettingsTab;
use crate::shared::{Answer, Approval};
use crate::ui_tests::{vault, Screen, SIZES};
use egui::accesskit::Toggled;
use egui::Pos2;
use std::time::{Duration, Instant};

type Win = Screen<App>;

fn at(page: Page, v: &Vault, size: usize) -> Win {
    let mut s = Screen::new(SIZES[size], v, App::new);
    s.app.page = page;
    s.settle();
    s
}

fn press(s: &mut Win, text: &str) {
    let at = s.need(text);
    s.click(at);
}

fn top(s: &Win, text: &str) -> f32 {
    s.need(text).y
}

fn on_row(s: &Win, name: &str, button: &str) -> Pos2 {
    let y = top(s, name);
    let near = s.seen.iter().filter(|x| x.whole && x.text.contains(button)).min_by_key(|x| (x.rect.center().y - y).abs() as i32);
    near.unwrap_or_else(|| panic!("no \"{button}\" beside \"{name}\"")).rect.center()
}

fn snippets(names: &[&str]) -> Vault {
    let mut v = vault();
    v.snippets = names.iter().map(|n| Snippet { name: n.to_string(), command: format!("echo {n}"), ..Default::default() }).collect();
    v
}

#[test]
fn new_things_start_without_a_server() {
    let mut s = at(Page::Forwarding, &vault(), 1);
    press(&mut s, "+ New tunnel");
    s.need("Pick a server");
    press(&mut s, "Save");
    assert!(s.app.vault.forwards.is_empty());
    s.app.page = Page::Apps;
    s.settle();
    press(&mut s, "+ New app");
    s.need("Pick a server");
    s.app.page = Page::LiveLogs;
    s.settle();
    press(&mut s, "+ Add a log");
    s.need("Pick a server");
}

#[test]
fn a_container_and_its_buttons_do_not_overlap() {
    use crate::services::{HostState, Kind, Listen, Listing, Service};
    let one = |name: &str| Service { name: name.into(), status: "running".into(), running: true, cpu: Some(12.5), mem: Some(842_000_000), uptime: "3 months".into(), detail: "metabase/metabase".into(), ports: vec![Listen { host: "127.0.0.1".into(), port: 3300 }], ..Default::default() };
    for points in SIZES.into_iter().chain([(1000.0, 640.0)]) {
        let mut s = Screen::new(points, &vault(), App::new);
        s.app.page = Page::Services;
        s.app.pages.server = "h0".into();
        s.app.pages.services.kind = Kind::Docker;
        s.app.pages.services.hub.hosts.lock().insert("h0".into(), HostState { listing: Some(Listing { docker: Some(Ok(vec![one("postgres"), one("metabase")])), ..Default::default() }), at: Some(Instant::now()), ..Default::default() });
        s.settle();
        let forward = s.seen.iter().find(|x| x.text.contains("Forward")).unwrap().rect.expand2(egui::Vec2::new(8.0, 0.0));
        for x in s.seen.iter().filter(|x| ["3 months", "803.0 MB", "12.5%"].contains(&x.text.as_str())) {
            assert!(x.whole && !x.cut && x.rect.right() < forward.left(), "\"{}\" at {points:?}", x.text);
        }
    }
}

#[test]
fn the_state_of_a_server_is_readable() {
    for points in SIZES.into_iter().chain([(1000.0, 640.0), (1180.0, 640.0)]) {
        let mut s = Screen::new(points, &vault(), App::new);
        s.app.page = Page::Inventory;
        s.app.pages.server = "h0".into();
        let now = crate::inventory::Snapshot { at: "2026-12-14 09:12:00".into(), os: "Ubuntu 24.04.3 LTS".into(), kernel: "6.8.0-88-generic".into(), uptime: "up 6 weeks, 5 days".into(), ..Default::default() };
        s.app.pages.inventory.history = Some(("h0".into(), vec![now]));
        s.settle();
        for text in ["Ubuntu 24.04.3 LTS", "6.8.0-88-generic", "6 weeks, 5 days"] {
            assert!(s.seen.iter().any(|x| x.text == text && !x.cut), "\"{text}\" at {points:?}");
        }
    }
}

#[test]
fn the_log_of_a_deploy_scrolls_under_the_mouse() {
    let mut v = vault();
    v.apps.push(crate::model::AppDef { id: "shop".into(), name: "shop".into(), host_id: "h0".into(), ..Default::default() });
    for (size, points) in SIZES.iter().enumerate() {
        let mut s = at(Page::Apps, &v, size);
        let job = crate::deploy::spawn(&s.app.shared.rt, "Deploy shop", |job| async move {
            (0..40).for_each(|i| job.log(format!("line {i}")));
            Ok(serde_json::json!({}))
        });
        while !job.is_done() {
            std::thread::sleep(Duration::from_millis(5));
        }
        s.app.pages.apps.jobs.insert("shop".into(), job);
        s.settle();
        press(&mut s, "Deploy shop: done");
        let last = s.need("line 39");
        s.scroll(Pos2::new(points.0 - 80.0, last.y), 4000.0);
        assert!(s.find("line 39").is_none(), "the log did not move at {points:?}");
    }
}

#[test]
fn a_database_and_its_buttons_do_not_overlap() {
    for (size, points) in SIZES.iter().enumerate() {
        let mut s = at(Page::Hosts, &vault(), size);
        let found = crate::job::Job::default();
        let db = |name: &str, container: &str| crate::backup::Found { kind: model::BackupKind::Postgres, container: container.into(), db: name.into() };
        let all = vec![db("shop", "postgres"), db("a_database_with_a_long_name_for_reports", "company-reports-postgres-1")];
        found.start(&s.app.shared.rt, &s.app.shared.ctx, async move { Ok(all) });
        s.app.dbview = Some(crate::dbopen::DbView { host: s.app.vault.hosts[1].clone(), found, address: Default::default() });
        std::thread::sleep(Duration::from_millis(100));
        s.settle();
        s.need("shop");
        let buttons: Vec<_> = s.seen.iter().filter(|x| x.text.contains("Terminal")).map(|x| x.rect).collect();
        assert_eq!(buttons.len(), 2);
        for x in s.seen.iter().filter(|x| x.text.contains("PostgreSQL") || x.text.contains("a_database")) {
            assert!(!buttons.iter().any(|b| b.intersects(x.rect)), "{} at {:?}", x.text, points);
        }
    }
}

#[test]
fn questions_show_all_they_are_about() {
    let v = vault();
    for (size, points) in SIZES.iter().enumerate() {
        let mut s = at(Page::Hosts, &v, size);
        let shown = |s: &Win, wanted: &[String]| wanted.iter().all(|w| s.seen.iter().any(|x| x.whole && x.text.contains(w.as_str())));
        let servers: Vec<String> = (20..25).map(|i| format!("machine-{i}")).collect();
        s.app.confirm = Some(crate::confirm::Ask::new("Run on 5 servers?", "The command runs on:", "Run", crate::confirm::Act::Quit).items(servers.iter().map(|n| (n.clone(), true)).collect()).code("uptime"));
        s.settle();
        assert!(shown(&s, &servers), "servers at {:?}", points);
        s.app.confirm = None;
        let lines: Vec<String> = (20..28).map(|i| format!("echo line-{i}")).collect();
        s.app.paste_confirm = Some((0, lines.join("\r"), false));
        s.settle();
        assert!(shown(&s, &lines), "pasted lines at {:?}", points);
        s.app.paste_confirm = None;
        let (reply, _answer) = std::sync::mpsc::channel();
        s.app.shared.approvals.lock().push(Approval { call: String::new(), id: 7, tool: "write_file".into(), summary: "Write a file".into(), details: lines.join("\n"), warning: String::new(), why: "Burrow asks because server-1 is marked as production.".into(), hosts: "server-1".into(), production: true, repeat: false, until: Instant::now() + Duration::from_secs(100), reply });
        s.settle();
        assert!(shown(&s, &lines), "what the agent does at {:?}", points);
        s.app.shared.approvals.lock().clear();
    }
}

#[test]
fn a_tunnel_without_a_name_is_named_after_its_port() {
    let mut s = at(Page::Forwarding, &vault(), 1);
    s.app.pages.fwd_edit = Some((PortForward { host_id: "h1".into(), dest_port: 5432, ..Default::default() }, true));
    s.settle();
    press(&mut s, "Save");
    assert_eq!(s.app.vault.forwards[0].name, "Port 5432");
}

#[test]
fn production_is_marked_where_a_server_is_picked() {
    let mut s = at(Page::Forwarding, &vault(), 1);
    press(&mut s, "+ New tunnel");
    press(&mut s, "Pick a server");
    let shown = s.seen.iter().find(|x| x.text.starts_with("server-0")).map(|x| x.text.clone());
    assert_eq!(shown.as_deref(), Some("server-0  PROD"));
}

#[test]
fn servers_chosen_for_one_snippet_stay_with_it() {
    let mut s = at(Page::Snippets, &snippets(&["uptime", "restart nginx"]), 1);
    let chosen = |s: &Win| s.nodes.iter().filter(|n| n.label().is_some_and(|l| l.starts_with("server-")) && n.toggled() == Some(Toggled::True)).count();
    let first = on_row(&s, "uptime", "Run on servers");
    s.click(first);
    press(&mut s, "server-3");
    assert_eq!(chosen(&s), 1);
    s.key(egui::Key::Escape);
    let second = on_row(&s, "restart nginx", "Run on servers");
    s.click(second);
    s.need("server-3");
    assert_eq!(chosen(&s), 0);
}

#[test]
fn results_show_under_their_snippet() {
    let v = snippets(&["first", "second"]);
    let mut s = at(Page::Snippets, &v, 1);
    s.app.pages.run_from = v.snippets[0].id.clone();
    s.app.pages.run_results.lock().push(("server-1".into(), "fine".into(), true));
    s.settle();
    assert!(top(&s, "echo first") < top(&s, "Results") && top(&s, "Results") < top(&s, "echo second"));
}

#[test]
fn editing_opens_where_you_clicked() {
    let v = snippets(&["first", "second", "third"]);
    let mut s = at(Page::Snippets, &v, 3);
    s.app.pages.snip_edit = Some((v.snippets[1].clone(), false));
    s.settle();
    assert!(top(&s, "echo first") < top(&s, "Commands (one per line)") && top(&s, "Commands (one per line)") < top(&s, "echo third"));
    let mut v = vault();
    for (i, n) in ["first", "second", "third"].iter().enumerate() {
        v.forwards.push(PortForward { name: n.to_string(), host_id: "h1".into(), bind_port: 9000 + i as u16, ..Default::default() });
        v.apps.push(model::AppDef { id: n.to_string(), name: n.to_string(), host_id: "h1".into(), ..Default::default() });
    }
    drop(s);
    let mut s = at(Page::Forwarding, &v, 3);
    s.app.pages.fwd_edit = Some((v.forwards[1].clone(), false));
    s.settle();
    assert!(top(&s, "first ·") < top(&s, "Through server") && top(&s, "Through server") < top(&s, "third ·"));
    s.app.page = Page::Apps;
    s.settle();
    let y = top(&s, "second");
    let edit = s.seen.iter().find(|x| x.text.contains("Edit") && x.rect.top() > y).unwrap().rect.center();
    s.click(edit);
    assert!(top(&s, "first") < top(&s, "Edit app") && top(&s, "Edit app") < s.seen.iter().find(|x| x.text == "third").map_or(f32::MAX, |x| x.rect.center().y));
}

#[test]
fn production_is_always_asked_about() {
    let mut v = vault();
    v.settings.confirm_close = false;
    let mut s = at(Page::Hosts, &v, 1);
    for (id, production) in [("h0", true), ("h1", false)] {
        let h = s.app.vault.host_by_id(id).unwrap().clone();
        assert_eq!(s.app.must_ask(production), production);
        s.app.open_terminal(&h, None, None);
        let session = s.app.active_session().unwrap().id;
        s.app.ask_paste(session, (0..540).map(|i| format!("echo {i}")).collect::<Vec<_>>().join("\r"));
        s.settle();
        s.need("and 340 more lines");
        assert_eq!(s.find("Don't ask again").is_some(), !production);
        assert_eq!(s.find("Settings > Files and safety").is_some(), !production);
        s.key(egui::Key::Enter);
        assert_eq!(s.app.paste_confirm.is_some(), production);
        s.key(egui::Key::Escape);
    }
}

#[test]
fn a_long_snippet_says_what_is_hidden() {
    let mut s = at(Page::Snippets, &vault(), 1);
    let command = (0..10).map(|i| format!("echo {i} {{{{name}}}}")).collect::<Vec<_>>().join("\n");
    s.app.snippet_ask = Some(SnippetAsk { snippet: Snippet { name: "long".into(), command, ..Default::default() }, values: vec![("name".into(), "x".into())], then: SnipThen::Paste });
    s.settle();
    s.need("and 4 more lines");
}

#[test]
fn looking_at_the_settings_does_not_answer_an_agent() {
    let mut s = at(Page::Hosts, &vault(), 1);
    let (reply, answer) = std::sync::mpsc::channel();
    s.app.shared.approvals.lock().push(Approval { call: String::new(), id: 7, tool: "run_command".into(), summary: "List files".into(), details: "ls".into(), warning: String::new(), why: "Burrow asks because server-1 is marked as production.".into(), hosts: "server-1".into(), production: false, repeat: false, until: Instant::now() + Duration::from_secs(100), reply });
    s.settle();
    s.need("Deny (Esc)");
    press(&mut s, "When to ask");
    assert!(s.app.page == Page::Agents);
    assert!(answer.try_recv().is_err());
    s.need("Permissions");
    press(&mut s, "Answer");
    s.need("An AI agent wants to do something");
    s.key(egui::Key::Escape);
    assert!(answer.try_recv() == Ok(Answer::No));
}

#[test]
fn servers_are_in_order_and_shown_once() {
    let mut v = vault();
    v.hosts = ["zeta", "Alpha", "mid"].iter().map(|n| Host { id: n.to_string(), label: n.to_string(), address: "10.0.0.1".into(), favorite: *n == "mid", ..Default::default() }).collect();
    let mut s = at(Page::Hosts, &v, 1);
    press(&mut s, "\u{E2F0}");
    assert!(s.app.vault.settings.list_view);
    assert_eq!(s.seen.iter().filter(|x| x.text == "mid").count(), 1);
    assert!(top(&s, "mid") < top(&s, "Alpha") && top(&s, "Alpha") < top(&s, "zeta"));
}

#[test]
fn the_danger_list_is_not_sold_as_a_wall() {
    let s = at(Page::Agents, &vault(), 3);
    s.need("It is a help, not a wall");
}

fn seen(s: &Win, text: &str) -> bool {
    s.seen.iter().any(|x| x.text.contains(text))
}

#[test]
fn the_server_menu_has_three_groups() {
    let mut s = at(Page::Hosts, &vault(), 3);
    let more = on_row(&s, "server-1", egui_phosphor::regular::DOTS_THREE_VERTICAL);
    s.click(more);
    let y = |t: &str| s.seen.iter().find(|x| x.text == t).unwrap_or_else(|| panic!("no {t}")).rect.center().y;
    assert!(y("CONNECT") < y("CHECK") && y("CHECK") < y("MANAGE"));
    assert!(top(&s, "Browse files") < y("CHECK") && top(&s, "Disk usage") > y("CHECK") && top(&s, "Duplicate") > y("MANAGE"));
}

#[test]
fn unused_pages_can_be_hidden() {
    let mut v = vault();
    v.settings.hidden_pages = vec!["Tunnels".into(), "Apps".into()];
    let mut s = at(Page::Hosts, &v, 1);
    assert!(!seen(&s, "Tunnels") && !s.seen.iter().any(|x| x.text == "Apps"));
    s.need("Snippets");
    s.app.page = Page::Forwarding;
    s.settle();
    s.need("+ New tunnel");
    let mut s = {
        drop(s);
        at(Page::Settings, &v, 3)
    };
    press(&mut s, "Appearance");
    s.need("Pages in the menu");
    press(&mut s, "Tunnels");
    assert_eq!(s.app.vault.settings.hidden_pages, ["Apps"]);
}

#[test]
fn rare_terminal_settings_wait_under_more() {
    let mut s = at(Page::Settings, &vault(), 3);
    s.app.pages.settings_tab = SettingsTab::Terminal;
    s.settle();
    s.need("Font size");
    assert!(!seen(&s, "Persistence") && !seen(&s, "Long commands"));
    press(&mut s, "More terminal settings");
    s.need("Persistence");
}

#[test]
fn sharing_starts_with_a_question() {
    let mut s = at(Page::Settings, &vault(), 3);
    s.app.pages.settings_tab = SettingsTab::Sharing;
    s.settle();
    s.need("What do you want to do?");
    assert!(!seen(&s, "through a git repository"));
    press(&mut s, "Share servers with a team");
    s.need("through a git repository");
}

#[test]
fn rare_server_fields_wait_under_advanced() {
    let mut s = at(Page::Hosts, &vault(), 3);
    s.app.edit_host("h1");
    s.settle();
    assert!(!seen(&s, "Keep-alive") && !seen(&s, "MAC address"));
    assert_eq!(s.seen.iter().filter(|x| x.text.contains("without connecting")).count(), 0);
    s.need("Password");
    press(&mut s, "Advanced");
    s.app.editor.as_mut().unwrap().host.keepalive_secs = 77;
    s.settle();
    assert!(seen(&s, "Keep-alive"));
    let mut v = vault();
    v.hosts[2].jump_host = "h1".into();
    drop(s);
    let mut s = at(Page::Hosts, &v, 3);
    s.app.edit_host("h2");
    s.settle();
    assert!(seen(&s, "Through server-1"));
}

#[test]
fn agents_have_three_ready_modes() {
    use crate::integrations::{Status, ALL};
    let mut s = at(Page::Agents, &vault(), 3);
    s.app.pages.mcp.lock().statuses = Some(ALL.iter().map(|c| (*c, Status::Missing)).collect());
    s.settle();
    s.need("Only look");
    press(&mut s, "Ask me about changes");
    let a = s.app.vault.settings.agent.clone();
    assert!(a.enabled && a.allow_exec && a.allow_file_write && !a.allow_secrets && a.confirm == model::ConfirmLevel::Changes && a.confirm_chosen);
    press(&mut s, "Only look");
    let a = s.app.vault.settings.agent.clone();
    assert!(a.enabled && !a.allow_exec && !a.allow_file_write && !a.allow_vault_edit && !a.allow_app_control && !a.allow_deploy && !a.allow_secrets);
    assert!(!seen(&s, "Run commands on servers"));
    press(&mut s, "Choose each permission");
    s.need("Run commands on servers");
}

#[test]
fn never_ask_names_what_is_still_asked() {
    use crate::integrations::{Status, ALL};
    for (size, (wide, tall)) in SIZES.into_iter().enumerate().skip(1) {
        let mut v = vault();
        v.settings.agent.confirm = model::ConfirmLevel::Off;
        v.settings.agent.confirm_chosen = true;
        let mut s = at(Page::Agents, &v, size);
        s.app.pages.mcp.lock().statuses = Some(ALL.iter().map(|c| (*c, Status::Missing)).collect());
        s.settle();
        let middle = Pos2::new(wide * 0.6, tall * 0.6);
        for _ in 0..30 {
            if s.find("Choose each permission").is_some() {
                break;
            }
            s.scroll(middle, -60.0);
        }
        assert!(seen(&s, "Burrow still asks before any change on production servers, before using files with passwords (such as .env) and before using folders"));
        press(&mut s, "Choose each permission");
        press(&mut s, "Ask before using files with passwords on servers, such as .env");
        assert!(!s.app.vault.settings.agent.ask_secret_files);
        press(&mut s, "Ask before any change");
        press(&mut s, "Ask as on other servers");
        assert_eq!(s.app.vault.settings.agent.on_production, model::ConfirmLevel::Off);
        assert_eq!(s.app.vault.settings.agent.still_asks().len(), 1);
        let cut: Vec<&str> = s.seen.iter().filter(|x| x.rect.right() > wide + 2.0).map(|x| x.text.as_str()).collect();
        assert!(cut.is_empty(), "{cut:?}");
    }
}

#[test]
fn an_opened_section_scrolls_into_view() {
    use crate::integrations::{Status, ALL};
    for (size, (wide, tall)) in SIZES.into_iter().enumerate().skip(1) {
        let mut s = at(Page::Agents, &vault(), size);
        s.app.pages.mcp.lock().statuses = Some(ALL.iter().map(|c| (*c, Status::Missing)).collect());
        s.settle();
        let middle = Pos2::new(wide * 0.6, tall * 0.6);
        for _ in 0..30 {
            if s.find("Choose each permission").is_some() {
                break;
            }
            s.scroll(middle, -60.0);
        }
        press(&mut s, "Choose each permission");
        s.need("See and set passwords and private keys");
    }
}

#[test]
fn side_panel_tabs_have_names() {
    let mut s = at(Page::Hosts, &vault(), 1);
    let h = s.app.vault.hosts[1].clone();
    s.app.open_terminal(&h, None, None);
    s.app.side_panel = true;
    s.settle();
    for name in ["Snippets", "History", "Session", "Services", "Look", "Agent"] {
        s.need(name);
    }
}

#[test]
fn a_backup_plan_shows_two_buttons() {
    let mut v = vault();
    v.backups.push(model::BackupJob { id: "b".into(), name: "nightly".into(), host_id: "h1".into(), target: "shop".into(), ..Default::default() });
    let mut s = at(Page::Backups, &v, 1);
    s.need("Back up now");
    s.need("Restore...");
    assert!(!seen(&s, "Files") && !seen(&s, egui_phosphor::regular::TRASH));
    let more = on_row(&s, "nightly", egui_phosphor::regular::DOTS_THREE_VERTICAL);
    s.click(more);
    s.need("Open the folder with copies");
    s.need("Delete this plan");
}

fn icon_at(s: &Win, icon: &str) -> Option<Pos2> {
    s.seen.iter().find(|x| x.whole && x.text == icon && x.rect.bottom() < 46.0).map(|x| x.rect.center())
}

fn open(s: &mut Win, ids: &[&str]) {
    for id in ids {
        let h = s.app.vault.host_by_id(id).unwrap().clone();
        s.app.open_terminal(&h, None, None);
    }
    s.settle();
}

fn tab_names(s: &Win) -> Vec<String> {
    let mut all: Vec<(f32, String)> = s.seen.iter().filter(|x| x.rect.bottom() < 46.0 && x.text.starts_with("server-")).map(|x| (x.rect.left(), x.text.clone())).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().map(|x| x.1).collect()
}

#[test]
fn pages_about_one_server_share_the_choice() {
    let mut s = at(Page::Hosts, &vault(), 1);
    crate::services_page::open_for(&mut s.app, "h3", None);
    s.settle();
    s.need("server-3");
    s.app.page = Page::Inventory;
    s.settle();
    s.need("server-3");
    press(&mut s, "Open on this server");
    s.need("Browse files");
    s.need("Disk usage");
}

#[test]
fn plus_offers_servers_and_a_new_one() {
    let mut v = vault();
    v.hosts[7].last_connected = "2026-12-20 10:00:00".into();
    let mut s = at(Page::Snippets, &v, 1);
    let plus = icon_at(&s, egui_phosphor::regular::PLUS).unwrap();
    s.click(plus);
    assert!(s.app.palette.is_none());
    assert!(top(&s, "New server") < top(&s, "server-7") && top(&s, "server-7") < top(&s, "server-1"));
    press(&mut s, "New server");
    assert!(s.app.editor.as_ref().is_some_and(|e| e.is_new));
}

#[test]
fn search_starts_with_recent_servers_and_puts_exact_names_first() {
    let mut v = vault();
    v.hosts[7].last_connected = "2026-12-20 10:00:00".into();
    let mut s = at(Page::Hosts, &v, 1);
    let list = |s: &Win| -> Vec<String> { {
        let mut all: Vec<(f64, String)> = s.nodes.iter().filter(|n| n.role() == egui::accesskit::Role::ListBoxOption).filter_map(|n| Some((n.bounds()?.y0, n.label()?.to_string()))).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.into_iter().map(|x| x.1).collect()
    } };
    s.app.palette = Some((String::new(), 0));
    s.settle();
    let all = list(&s);
    assert!(all[0].contains("server-7"), "{all:?}");
    assert!(!all.iter().any(|x| x.contains("Files on") || x.contains("System overview")), "{all:?}");
    s.app.palette = Some(("server-1".into(), 0));
    s.settle();
    assert!(list(&s)[0].contains("server-1,"), "{:?}", list(&s));
    s.app.palette = Some(("keys".into(), 0));
    s.settle();
    assert!(list(&s)[0].contains("Keys"), "{:?}", list(&s));
}

#[test]
fn tabs_can_be_moved_and_closed_from_a_menu() {
    let mut s = at(Page::Hosts, &vault(), 3);
    open(&mut s, &["h1", "h2", "h3"]);
    assert_eq!(tab_names(&s), ["server-1", "server-2", "server-3"]);
    s.app.move_tab(3, 1);
    s.settle();
    assert_eq!(tab_names(&s), ["server-3", "server-1", "server-2"]);
    assert_eq!(s.app.active, 1);
    let tab = |s: &Win, name: &str| s.seen.iter().find(|x| x.text == name && x.rect.bottom() < 46.0).unwrap().rect.center();
    let (from, to) = (tab(&s, "server-3"), tab(&s, "server-2"));
    s.drag(from, to);
    assert_eq!(tab_names(&s), ["server-1", "server-2", "server-3"]);
    let at = tab(&s, "server-2");
    s.right_click(at);
    s.need("Close the tabs to the right");
    press(&mut s, "Close the other tabs");
    assert_eq!(tab_names(&s), ["server-2"]);
}

#[test]
fn tabs_that_do_not_fit_are_listed() {
    let mut s = at(Page::Hosts, &vault(), 0);
    open(&mut s, &["h1"]);
    assert!(icon_at(&s, egui_phosphor::regular::CARET_DOWN).is_none());
    open(&mut s, &["h2", "h3", "h4", "h5", "h6", "h7", "h8", "h9"]);
    let more = icon_at(&s, egui_phosphor::regular::CARET_DOWN).expect("no list of tabs");
    s.click(more);
    let first = s.seen.iter().find(|x| x.text.contains("server-1") && x.rect.top() > 46.0 && x.rect.left() > 300.0).unwrap().rect.center();
    s.click(first);
    assert_eq!(s.app.active, 1);
}

#[test]
fn pages_are_called_what_they_are() {
    let titles: Vec<&str> = crate::pages::MENU.iter().flat_map(|g| g.2.iter().map(|p| p.1)).collect();
    for name in ["Connections", "Live logs", "Scenarios"] {
        assert!(titles.contains(&name), "{name}");
    }
    assert!(!titles.contains(&"History") && !titles.contains(&"Logs"));
}

#[test]
fn typing_into_all_panes_is_one_click_away() {
    let mut s = at(Page::Hosts, &vault(), 1);
    open(&mut s, &["h1"]);
    let icon = egui_phosphor::regular::BROADCAST;
    assert!(icon_at(&s, icon).is_none());
    s.app.split_active();
    s.settle();
    let at = icon_at(&s, icon).expect("no button");
    s.click(at);
    assert!(matches!(&s.app.tabs[1], crate::app::Tab::Term(p) if p.together));
}

#[test]
fn a_download_from_a_terminal_shows_its_progress() {
    let mut s = at(Page::Hosts, &vault(), 1);
    open(&mut s, &["h1"]);
    let session = s.app.active_session().unwrap();
    s.app.download_from(&session, "burrow-test.log");
    s.settle();
    s.need("Transfers");
    assert!(seen(&s, "burrow-test.log →"));
}

#[test]
fn a_closed_window_goes_beside_the_clock() {
    use crate::tray::{self, Act};
    use egui::ViewportCommand as Cmd;
    let mut s = at(Page::Hosts, &vault(), 1);
    assert!(!s.app.vault.settings.alerts.enabled);
    for _ in 0..2 {
        s.close_window();
        assert!(s.commands.contains(&Cmd::CancelClose) && s.commands.contains(&Cmd::Visible(false)), "{:?}", s.commands);
        assert!(tray::hidden());
        tray::press(Act::Open);
        s.pass(vec![]);
        assert!(s.commands.contains(&Cmd::Visible(true)) && !tray::hidden(), "{:?}", s.commands);
    }
    s.close_window();
    let (reply, _answer) = std::sync::mpsc::channel();
    s.app.shared.approvals.lock().push(Approval { call: String::new(), id: 9, tool: "run_command".into(), summary: "x".into(), details: "ls".into(), warning: String::new(), why: "Burrow asks because server-1 is marked as production.".into(), hosts: "server-1".into(), production: false, repeat: false, until: Instant::now() + Duration::from_secs(100), reply });
    s.pass(vec![]);
    assert!(s.commands.contains(&Cmd::Visible(true)) && !tray::hidden(), "{:?}", s.commands);
    s.app.shared.approvals.lock().clear();
    s.close_window();
    tray::press(Act::Quit);
    s.pass(vec![]);
    assert!(s.commands.contains(&Cmd::Close), "{:?}", s.commands);
}

#[test]
fn the_icon_is_there_while_burrow_runs() {
    use crate::tray::{self, Act};
    use egui::ViewportCommand as Cmd;
    let mut s = at(Page::Hosts, &vault(), 1);
    assert!(tray::placed() && !tray::hidden());
    assert!(!s.commands.contains(&Cmd::Focus));
    tray::press(Act::Open);
    s.pass(vec![]);
    assert!(s.commands.contains(&Cmd::Focus) && tray::placed(), "{:?}", s.commands);
    s.close_window();
    tray::press(Act::Open);
    s.pass(vec![]);
    assert!(!tray::hidden() && tray::placed());
    tray::press(Act::Quit);
    s.pass(vec![]);
    assert!(s.commands.contains(&Cmd::Close), "{:?}", s.commands);
}

#[test]
fn starting_burrow_again_opens_the_hidden_window() {
    use egui::ViewportCommand as Cmd;
    let mut s = at(Page::Hosts, &vault(), 1);
    assert!(crate::instance::first(None));
    assert!(!crate::instance::first(None));
    s.pass(vec![]);
    assert!(s.commands.contains(&Cmd::Focus), "{:?}", s.commands);
    s.close_window();
    assert!(crate::tray::hidden());
    let link = crate::links::Link::parse("burrow://files/server-1").unwrap();
    assert!(!crate::instance::first(Some(&crate::instance::Wish::Link(link, true))));
    s.pass(vec![]);
    assert_eq!(s.app.tabs.len(), 2);
    assert!(s.commands.contains(&Cmd::Visible(true)) && !crate::tray::hidden(), "{:?}", s.commands);
}

#[test]
fn closing_quits_when_burrow_may_not_stay() {
    let mut s = at(Page::Settings, &vault(), 1);
    press(&mut s, "General");
    press(&mut s, "Keep running in the background when I close the window");
    s.close_window();
    assert!(s.commands.is_empty() && !crate::tray::hidden(), "{:?}", s.commands);
}

#[test]
fn general_settings_come_first_and_fit() {
    for i in 0..4 {
        let s = at(Page::Settings, &vault(), i);
        for text in ["When Burrow starts", "Keep running in the background when I close the window", "Updates", "Check for updates when Burrow starts"] {
            s.need(text);
        }
        assert_eq!(covered(&s), [""; 0], "size {i}");
    }
}

#[test]
fn the_burrow_command_is_offered_at_the_first_start_and_in_general() {
    let name = "Add the burrow command to PATH";
    let ticked = |s: &Win| s.nodes.iter().find(|n| n.label() == Some(name)).unwrap_or_else(|| panic!("no {name}")).toggled() == Some(Toggled::True);
    for i in 0..4 {
        let mut v = Vault::starter();
        v.settings.check_updates = false;
        v.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        let mut s = at(Page::Hosts, &v, i);
        s.need("Welcome to Burrow");
        assert!(!ticked(&s) && !crate::cli::added());
        press(&mut s, name);
        assert!(ticked(&s) && crate::cli::added());
        s.app.page = Page::Settings;
        s.settle();
        assert!(ticked(&s));
        press(&mut s, name);
        assert!(!ticked(&s) && !crate::cli::added());
    }
}

#[test]
fn without_a_tray_burrow_stays_only_for_work() {
    let mut s = at(Page::Hosts, &vault(), 1);
    assert!(!s.app.works_in_background());
    s.app.vault.settings.alerts.enabled = true;
    assert!(s.app.works_in_background());
    s.app.vault.settings.alerts.enabled = false;
    s.app.vault.backups = vec![model::BackupJob { every_hours: 24, ..Default::default() }];
    assert!(s.app.works_in_background());
    s.app.vault.backups[0].every_hours = 0;
    assert!(!s.app.works_in_background());
    let f = tunnel("127.0.0.1");
    s.app.shared.start_forward(f, s.app.vault.clone(), false).unwrap();
    assert!(s.app.works_in_background());
}

fn tunnel(bind: &str) -> PortForward {
    PortForward { name: "panel".into(), host_id: "h1".into(), bind_address: bind.into(), dest_port: 5432, ..Default::default() }
}

#[test]
fn a_tunnel_is_opened_to_the_network_with_one_click() {
    for i in 0..4 {
        let mut v = vault();
        v.forwards = vec![tunnel("127.0.0.1")];
        let mut s = at(Page::Forwarding, &v, i);
        s.app.pages.fwd_edit = Some((v.forwards[0].clone(), false));
        s.settle();
        assert!(!seen(&s, "Anyone on your network"));
        let bound = |s: &Win| s.app.pages.fwd_edit.as_ref().unwrap().0.bind_address.clone();
        press(&mut s, "My whole network");
        assert_eq!(bound(&s), "0.0.0.0");
        s.need("Anyone on your network");
        if let Some(ip) = crate::lan_sync::local_ipv4() {
            s.need(&format!("http://{ip}:8080"));
        }
        assert_eq!(covered(&s), [""; 0], "size {i}");
        press(&mut s, "Only this computer");
        assert_eq!(bound(&s), "127.0.0.1");
        press(&mut s, "My whole network");
        press(&mut s, "Save");
        assert_eq!(s.app.vault.forwards[0].bind_address, "0.0.0.0");
        s.need("Open to your whole network");
    }
}

fn run(s: &mut Win, fwd: &PortForward, status: &str) {
    let on = crate::ssh::ActiveForward {
        forward: fwd.clone(),
        stop: Default::default(),
        status: std::sync::Arc::new(parking_lot::Mutex::new(status.into())),
        running: std::sync::Arc::new(true.into()),
        connections: Default::default(),
    };
    *s.app.shared.forwards.lock() = vec![on];
    s.settle();
    s.sent.clear();
}

fn copied(s: &mut Win) -> Vec<String> {
    let copy = egui_phosphor::regular::COPY;
    let all: Vec<Pos2> = s.seen.iter().filter(|x| x.whole && x.text == copy).map(|x| x.rect.center()).collect();
    all.into_iter().for_each(|at| s.click(at));
    s.sent.drain(..).filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t) } else { None }).collect()
}

fn opened(s: &mut Win) -> Vec<String> {
    s.sent.drain(..).filter_map(|c| if let egui::OutputCommand::OpenUrl(o) = c { Some(o.url) } else { None }).collect()
}

#[test]
fn a_running_tunnel_opens_in_the_browser_and_its_address_can_be_copied() {
    for i in 0..4 {
        let mut v = vault();
        v.forwards = vec![tunnel("127.0.0.1")];
        let mut s = at(Page::Forwarding, &v, i);
        assert!(copied(&mut s).is_empty());
        run(&mut s, &v.forwards[0], "Active");
        let link = format!("{}  127.0.0.1:8080", egui_phosphor::regular::GLOBE);
        press(&mut s, &link);
        assert_eq!(opened(&mut s), ["http://127.0.0.1:8080"]);
        assert_eq!(copied(&mut s), ["127.0.0.1:8080"]);
        assert_eq!(covered(&s), [""; 0], "size {i}");
        run(&mut s, &v.forwards[0], "Connecting to server-1...");
        press(&mut s, &link);
        assert!(opened(&mut s).is_empty());
        assert_eq!(copied(&mut s), ["127.0.0.1:8080"]);
    }
}

#[test]
fn a_tunnel_open_to_the_network_shows_both_addresses() {
    for i in 0..4 {
        let mut v = vault();
        v.forwards = vec![PortForward { dest_port: 443, ..tunnel("0.0.0.0") }];
        let mut s = at(Page::Forwarding, &v, i);
        run(&mut s, &v.forwards[0], "Active");
        press(&mut s, &format!("{}  localhost:8080", egui_phosphor::regular::GLOBE));
        assert_eq!(opened(&mut s), ["https://localhost:8080"]);
        let mut all = vec!["localhost:8080".to_string()];
        all.extend(crate::lan_sync::local_ipv4().map(|ip| format!("{ip}:8080")));
        assert_eq!(copied(&mut s), all);
        assert_eq!(covered(&s), [""; 0], "size {i}");
    }
}

#[test]
fn tunnels_that_are_not_websites_here_are_only_copied() {
    use crate::model::ForwardKind::{Dynamic, Remote};
    for (kind, bind, address) in [(Dynamic, "127.0.0.1", "127.0.0.1:8080"), (Remote, "127.0.0.1", "127.0.0.1:8080"), (Remote, "0.0.0.0", "192.0.2.1:8080"), (Dynamic, "::1", "[::1]:8080")] {
        let mut v = vault();
        v.forwards = vec![PortForward { kind, ..tunnel(bind) }];
        let mut s = at(Page::Forwarding, &v, 1);
        run(&mut s, &v.forwards[0], "Active");
        assert!(!seen(&s, egui_phosphor::regular::GLOBE));
        assert_eq!(copied(&mut s), [address]);
    }
}

#[test]
fn a_tunnel_keeps_an_address_typed_by_hand() {
    let mut s = at(Page::Forwarding, &vault(), 1);
    s.app.pages.fwd_edit = Some((tunnel("192.168.7.7"), true));
    s.settle();
    s.need("192.168.7.7");
    press(&mut s, "Only this computer");
    assert!(!seen(&s, "192.168.7.7"));
    press(&mut s, "Another address");
    s.app.pages.fwd_edit.as_mut().unwrap().0.bind_address = String::new();
    s.settle();
    press(&mut s, "Save");
    assert!(s.app.vault.forwards.is_empty());
    s.app.pages.fwd_edit.as_mut().unwrap().0.bind_address = "127.0.0.1".into();
    s.settle();
    s.need("127.0.0.1");
    press(&mut s, "Save");
    assert_eq!(s.app.vault.forwards[0].bind_address, "127.0.0.1");
}

#[test]
fn a_service_is_forwarded_to_the_network_when_asked() {
    use crate::services::{HostState, Listing, Service};
    for wide in [false, true] {
        let mut s = at(Page::Services, &vault(), 1);
        s.app.pages.server = "h1".into();
        let one = Service { name: "shop".into(), status: "online".into(), running: true, ports: vec![crate::services::Listen { host: "127.0.0.1".into(), port: 47311 }], ..Default::default() };
        s.app.pages.services.hub.hosts.lock().insert("h1".into(), HostState { listing: Some(Listing { pm2: Some(Ok(vec![one])), ..Default::default() }), at: Some(Instant::now()), ..Default::default() });
        s.settle();
        press(&mut s, "Forward");
        s.need("only you can reach it");
        if wide {
            press(&mut s, "Other devices on my network can open it too");
            assert!(!seen(&s, "only you can reach it"));
        }
        let at = s.seen.iter().rfind(|x| x.text == "Forward").unwrap().rect.center();
        s.click(at);
        assert_eq!(s.app.vault.forwards[0].bind_address, if wide { "0.0.0.0" } else { "127.0.0.1" });
    }
}

#[test]
fn a_forward_starts_while_the_window_is_hidden() {
    let mut s = at(Page::Hosts, &vault(), 1);
    let fwd = tunnel("127.0.0.1");
    s.app.pages.services.pending = Some(crate::services_page::Pending { fwd: fwd.clone(), open: false, path: String::new(), since: Instant::now(), started: false });
    s.app.while_locked(&egui::Context::default());
    assert!(s.app.shared.forward_status(&fwd.id).is_some());
}

fn buttons(s: &Win) -> Vec<(String, egui::Rect)> {
    s.nodes.iter().filter(|n| n.role() == egui::accesskit::Role::Button).filter_map(|n| n.bounds().map(|b| (n.label().unwrap_or_default().to_string(), egui::Rect::from_min_max(Pos2::new(b.x0 as f32, b.y0 as f32), Pos2::new(b.x1 as f32, b.y1 as f32))))).collect()
}

fn covered(s: &Win) -> Vec<String> {
    let all = buttons(s);
    let mut out = vec![];
    for x in &s.seen {
        for (name, r) in &all {
            let own = r.expand(2.0).contains_rect(x.rect) || x.rect.expand(2.0).contains_rect(*r);
            if !own && r.shrink(3.0).intersects(x.rect.shrink(3.0)) {
                out.push(format!("{} / {name}", x.text));
            }
        }
    }
    out
}

#[test]
fn nothing_is_covered_in_a_small_window() {
    use crate::services::{HostState, Listing, Service};
    let mut s = at(Page::Services, &vault(), 0);
    s.app.pages.server = "h0".into();
    let one = Service { name: "shop".into(), status: "online".into(), running: true, cpu: Some(3.1), mem: Some(184_200_000), restarts: Some(0), ports: vec![crate::services::Listen { host: "127.0.0.1".into(), port: 3000 }], ..Default::default() };
    s.app.pages.services.hub.hosts.lock().insert("h0".into(), HostState { listing: Some(Listing { pm2: Some(Ok(vec![one])), ..Default::default() }), at: Some(Instant::now()), ..Default::default() });
    s.settle();
    s.need("175.7 MB");
    assert_eq!(covered(&s), [""; 0]);
    assert_eq!(s.seen.iter().filter(|x| x.text.contains("PROD")).count(), 1);
    s.app.page = Page::Inventory;
    s.app.pages.inventory.history = Some(("h0".into(), vec![crate::inventory::Snapshot { at: "2026-12-14 09:12:00".into(), os: "Ubuntu".into(), ..Default::default() }; 12]));
    s.settle();
    s.need("Forget scans");
    assert_eq!(covered(&s), [""; 0]);
    let right = buttons(&s).iter().filter(|b| b.1.top() > 46.0).map(|b| b.1.right()).fold(0.0, f32::max);
    assert!(right <= 820.0 - 12.0, "a button ends at {right}");
}

#[test]
fn messages_do_not_cover_the_save_button() {
    for i in 0..4 {
        let mut s = at(Page::Hosts, &vault(), i);
        s.app.edit_host("h1");
        s.app.toast("The backup of the shop database failed because the server did not answer", false);
        s.settle();
        let toast = s.find("The backup of the shop").unwrap().rect;
        let left = s.seen.iter().find(|x| x.text == "Edit server").unwrap().rect.left();
        assert!(toast.right() < left, "size {i}: {toast:?} over the editor at {left}");
    }
}

#[test]
fn small_buttons_have_room_around_the_text() {
    let mut s = at(Page::Backups, &vault(), 1);
    s.settle();
    let (name, r) = buttons(&s).into_iter().find(|b| b.0.contains("I have a recovery key")).unwrap();
    assert!(r.height() >= 21.0, "{name} is {} high", r.height());
}

#[test]
fn the_list_fits_beside_the_open_editor() {
    let mut s = at(Page::Hosts, &vault(), 0);
    s.app.edit_host("h1");
    s.settle();
    let edge = s.app.editor_left;
    let over: Vec<String> = s.seen.iter().filter(|x| x.rect.top() > 46.0 && x.rect.left() < edge && x.rect.right() > edge - 4.0).map(|x| x.text.clone()).collect();
    assert_eq!(over, [""; 0], "over the edge at {edge}");
    let cut: Vec<String> = buttons(&s).into_iter().filter(|b| b.1.top() > 46.0 && b.1.left() < edge && b.1.right() > edge - 12.0).map(|b| b.0).collect();
    assert_eq!(cut, [""; 0]);
    s.need("Connections");
    s.need("All groups");
}

#[test]
fn search_marks_production() {
    let mut s = at(Page::Snippets, &vault(), 1);
    s.app.palette = Some(("server-0".into(), 0));
    s.settle();
    s.need("PROD");
}

#[test]
fn the_window_can_reach_the_clipboard_and_the_browser() {
    let line = include_str!("../Cargo.toml").lines().find(|l| l.starts_with("eframe = ")).unwrap();
    for part in ["\"clipboard\"", "\"links\""] {
        assert!(line.contains(part), "eframe is built without {part}");
    }
}
