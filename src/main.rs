#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apps_page;
mod deploy;
mod files;
mod integrations;
mod mcp;
mod model;
mod pages;
mod secure;
mod shared;
mod ssh;
mod term;
mod ui;
mod update;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp") {
        mcp::serve();
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Burrow - SSH terminal, files and tunnels\n\n  burrow        open the app\n  burrow --mcp  run the MCP server for AI agents (stdio)");
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build().expect("runtime");
    let handle = rt.handle().clone();

    let mut vp = egui::ViewportBuilder::default()
        .with_title("Burrow")
        .with_inner_size([1360.0, 840.0])
        .with_min_inner_size([820.0, 520.0])
        .with_drag_and_drop(true);
    if let Some(icon) = ui::app_icon() {
        vp = vp.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    if let Err(e) = eframe::run_native("Burrow", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, handle))))) {
        eprintln!("{e}");
    }
    drop(rt);
}
