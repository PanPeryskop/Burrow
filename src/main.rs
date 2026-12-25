#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod a11y;
mod access;
mod agent_page;
mod alerts;
mod ai;
mod app;
mod apps_page;
mod ask;
mod backup;
mod branches;
mod bundle_page;
mod calendar;
mod changes_page;
mod cli;
mod crash;
mod cron;
mod compare;
mod confirm;
mod dbopen;
mod dbbrowse;
mod disk;
mod docker;
mod done;
mod files;
mod first_run;
mod folder_sync;
mod hello;
mod history;
mod imports;
mod instance;
mod integrations;
mod job;
mod keys;
mod inventory_page;
mod lan_sync;
mod lan_sync_page;
mod links;
#[cfg(test)]
mod live_deploy_tests;
#[cfg(test)]
mod live_ssh_tests;
mod local;
mod lock;
mod logs;
mod mcp;
mod notes;
mod pages;
mod panes;
mod remote_edit;
mod planned;
mod preview;
mod record;
mod scenarios;
mod security;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod agent_tests;
mod services_page;
mod shared;
mod status_page;
mod team;
mod term;
mod timed;
mod tray;
mod ui;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod ux_tests;
#[cfg(test)]
mod core_tests;
mod update;
#[cfg(test)]
mod upgrade_tests;
mod wol;
mod workspace;

use burrow_core::{blocks, bundle, certs, clock, cmd_history, danger, deploy, diagnose, fleet, inventory, model, persist, release_diff, sealed, secure, services, ssh, ssh_cert, sudo, transfer, undo, vault_key};
#[cfg(test)]
use burrow_core::test_shell;

fn ask_window_about_new_servers() {
    ssh::confirm_identity_with(|q| shared::bridge_call("confirm_identity", q));
}

fn main() {
    ask_window_about_new_servers();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp") {
        mcp::serve();
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--gen-update-key") {
        let dir = std::path::PathBuf::from(args.get(i + 1).map(String::as_str).unwrap_or(".secrets"));
        match update::generate_key(&dir) {
            Ok(public) => {
                let _ = std::fs::write(dir.join("update-key.pub"), &public);
                println!("{public}");
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--sign-update") {
        for f in &args[i + 1..] {
            if let Err(e) = update::sign_file(std::path::Path::new(f)) {
                eprintln!("{f}: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(code) = cli::start(&args[1..]) {
        std::process::exit(code);
    }

    if let Some(f) = args.iter().skip(1).find(|a| a.to_lowercase().ends_with(".burrow")) {
        let _ = bundle::OPEN_FILE.set(f.clone());
    }
    #[cfg(unix)]
    if args.len() == 1 && cli::leave_console() {
        return;
    }
    let link = links::AT_START.get().map(|(l, trusted)| instance::Wish::Link(l.clone(), *trusted));
    let file = bundle::OPEN_FILE.get().map(|f| instance::Wish::File(f.into()));
    if !instance::first(link.or(file).as_ref()) {
        return;
    }
    #[cfg(windows)]
    cli::refresh_command();

    crash::install();
    match std::panic::catch_unwind(start) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => crash::no_window(&e),
        Err(_) => crash::crashed(),
    }
}

fn start() -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build().expect("runtime");
    let handle = rt.handle().clone();

    let saved = app::saved_window();
    let mut vp = egui::ViewportBuilder::default()
        .with_title("Burrow")
        .with_inner_size(saved.map_or([1280.0, 800.0], |w| [w.width, w.height]))
        .with_maximized(saved.is_some_and(|w| w.maximized))
        .with_min_inner_size([820.0, 520.0])
        .with_drag_and_drop(true);
    if let Some(icon) = ui::app_icon() {
        vp = vp.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    let r = eframe::run_native("Burrow", options, Box::new(move |cc| Ok(Box::new(lock::Gate::new(&cc.egui_ctx, handle)))));
    drop(rt);
    r.map_err(|e| e.to_string())
}
