#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod layout;
mod native;
mod theme;
mod widgets;

fn should_show_startup_error_box(args: &[String]) -> bool {
    !args
        .iter()
        .any(|arg| arg == "--smoke-test" || arg == "--host-smoke-test")
}

fn main() {
    if let Some(code) = deskweave_win_host::handle_maintenance_args() {
        std::process::exit(code);
    }
    if let Err(error) = app::run() {
        eprintln!("DeskWeave: {error:#}");
        let args: Vec<String> = std::env::args().collect();
        if should_show_startup_error_box(&args) {
            native::error_box(&format!("DeskWeave 启动失败：\n{error:#}"));
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_error_dialog_never_blocks_automated_smoke_modes() {
        for mode in [None, Some("--preview"), Some("--autostart")] {
            let mut args = vec!["DeskWeave.exe".to_owned()];
            args.extend(mode.map(str::to_owned));
            assert!(should_show_startup_error_box(&args));
        }
        for mode in ["--smoke-test", "--host-smoke-test"] {
            let args = vec!["DeskWeave.exe".to_owned(), mode.to_owned()];
            assert!(!should_show_startup_error_box(&args));
        }
    }
}
