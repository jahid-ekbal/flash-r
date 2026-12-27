mod cli;
mod doctor;
mod net;
mod providers;
mod transcode;
mod tui;

use clap::Parser;
use cli::Cli;
use flash_r_common::log;
use flash_r_common::paths::AppPaths;
use net::updater::cleanup_old_binaries;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let cli = Cli::parse();
    let paths = AppPaths::resolve(cli.portable);
    let _ = paths.ensure_dirs();
    cleanup_old_binaries(&paths);
    log::init(&paths, "cli");

    let launch_tui = cli.command.is_none() && !cli.render && !cli.startup && !cli.optimize;
    if launch_tui {
        let mut app = tui::screens::App::new(paths);
        app.run();
        return;
    }

    let json = cli.json;
    if let Err(err) = cli::dispatch(cli, &paths) {
        if json {
            println!(
                "{}",
                serde_json::json!({"ok": false, "error": err})
            );
        } else {
            eprintln!("error: {err}");
        }
        std::process::exit(1);
    }
}
