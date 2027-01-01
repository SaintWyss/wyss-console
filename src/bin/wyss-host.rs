fn main() {
    nix::port::init();
    #[cfg(windows)]
    panel();
    use wyss_console::native::claude_activity as claude;
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        #[cfg(unix)]
        Some(claude::LAUNCH) => {
            let error = claude::launch(&args.collect::<Vec<_>>());
            eprintln!("wyss-host: {error}");
            std::process::exit(126);
        }
        Some(claude::RECEIVE) => {
            let args = args.collect::<Vec<_>>();
            #[cfg(windows)]
            if args.get(1).is_some_and(|channel| channel == "status") {
                let _ = claude::status(&args, std::io::stdin().lock(), &mut std::io::stdout().lock());
                return;
            }
            claude::receive(&args, std::io::stdin().lock());
            return;
        }
        _ => {}
    }
    if std::env::args_os().nth(1).is_some() {
        eprintln!("uso: wyss-host");
        std::process::exit(2);
    }
    // Started apart from the window: what is typed in a terminal must not end the host.
    #[cfg(windows)]
    nix::port::process::hear_ctrl_c();
    std::process::exit(wyss_console::host::run());
}

/// `wyss-panel.exe` is a copy of this program: the window has no console to answer in.
#[cfg(windows)]
fn panel() {
    let named = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|n| n.eq_ignore_ascii_case("wyss-panel")));
    if named != Some(true) {
        return;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = std::env::current_dir()
        .and_then(|cwd| wyss_console::project::command(&cwd, &args, &mut std::io::stdin().lock(), &mut std::io::stdout().lock()));
    if let Err(error) = &result {
        eprintln!("wyss-panel: {error}");
    }
    std::process::exit(i32::from(result.is_err()));
}
