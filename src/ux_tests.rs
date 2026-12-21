use crate::app::{App, Page, SnipThen, SnippetAsk};
use crate::model::{self, Host, PortForward, Snippet, Vault};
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
    s.app.shared.approvals.lock().push(Approval { call: String::new(), id: 7, tool: "run_command".into(), summary: "List files".into(), details: "ls".into(), warning: String::new(), hosts: "server-1".into(), production: false, repeat: false, until: Instant::now() + Duration::from_secs(100), reply });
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
    s.need("Pages in the menu");
    press(&mut s, "Tunnels");
    assert_eq!(s.app.vault.settings.hidden_pages, ["Apps"]);
}

#[test]
fn rare_terminal_settings_wait_under_more() {
    let mut s = at(Page::Settings, &vault(), 3);
    s.app.pages.settings_tab = 1;
    s.settle();
    s.need("Font size");
    assert!(!seen(&s, "Persistence") && !seen(&s, "Long commands"));
    press(&mut s, "More terminal settings");
    s.need("Persistence");
}

#[test]
fn sharing_starts_with_a_question() {
    let mut s = at(Page::Settings, &vault(), 3);
    s.app.pages.settings_tab = 4;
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
    let mut s = at(Page::Agents, &vault(), 3);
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
