#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_page;
mod alerts;
mod ai;
mod app;
mod apps_page;
mod ask;
mod backup;
mod bundle;
mod bundle_page;
mod certs;
mod changes_page;
mod crash;
mod cron;
mod cmd_history;
mod confirm;
mod danger;
mod dbopen;
mod diagnose;
mod deploy;
mod disk;
mod files;
mod fleet;
mod integrations;
mod job;
mod inventory;
mod inventory_page;
mod lan_sync;
mod lan_sync_page;
#[cfg(test)]
mod live_ssh_tests;
mod local;
mod lock;
mod mcp;
mod model;
mod notes;
mod pages;
mod remote_edit;
mod persist;
mod secure;
mod security;
mod services;
mod services_page;
mod shared;
mod ssh;
mod term;
mod transfer;
mod ui;
#[cfg(test)]
mod ui_tests;
mod undo;
mod update;
#[cfg(test)]
mod upgrade_tests;
mod vault_key;
mod wol;

fn main() {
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
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Burrow - SSH terminal, files and tunnels\n\n  burrow        open the app\n  burrow --mcp  run the MCP server for AI agents (stdio)");
        return;
    }

    if let Some(f) = args.iter().skip(1).find(|a| a.to_lowercase().ends_with(".burrow")) {
        let _ = bundle::OPEN_FILE.set(f.clone());
    }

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

    let mut vp = egui::ViewportBuilder::default()
        .with_title("Burrow")
        .with_inner_size(app::saved_window().map_or([1280.0, 800.0], |w| [w.width, w.height]))
        .with_maximized(app::saved_window().is_some_and(|w| w.maximized))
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
