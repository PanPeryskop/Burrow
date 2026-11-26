// Embeds the app icon and version info into the Windows .exe (Explorer, taskbar, Alt+Tab).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Burrow");
        res.set("FileDescription", "Burrow - SSH terminal, files and tunnels");
        if let Err(e) = res.compile() {
            // Not fatal: the app still works, it just shows the default exe icon.
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}
