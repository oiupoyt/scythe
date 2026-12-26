#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

/// The name this program was started as.
///
/// `current_exe()` reads /proc/self/exe, which resolves symlinks to the real
/// file, so the installed `scythe-daemon` and `scythe-ui` names would all
/// come out as "scythe". argv[0] keeps the name that was used.
fn invoked_as() -> String {
    std::env::args_os()
        .next()
        .and_then(|arg0| std::path::Path::new(&arg0).file_stem().map(|stem| stem.to_string_lossy().to_string()))
        .unwrap_or_default()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let request = scythe::cli::parse(&invoked_as(), &args).unwrap_or_else(|e| {
        eprintln!("scythe: {}\nRun 'scythe --help' for usage.", e);
        std::process::exit(2);
    });
    #[cfg(all(target_os = "linux", feature = "bundled"))]
    scythe::platform::find_certificates();
    // The daemon looks for its session itself, and waits for it.
    #[cfg(target_os = "linux")]
    if request != scythe::cli::Request::Daemon {
        scythe::session::complete_env();
    }
    if let Err(e) = scythe::client::run(request) {
        eprintln!("scythe: {}", e);
        std::process::exit(1);
    }
}
