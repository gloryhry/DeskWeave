#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod layout;
mod native;
mod theme;
mod widgets;

fn main() {
    if let Some(code) = bizhi_win_host::handle_maintenance_args() {
        std::process::exit(code);
    }
    if let Err(error) = app::run() {
        eprintln!("bizhi: {error:#}");
        native::error_box(&format!("bizhi 启动失败：\n{error:#}"));
        std::process::exit(1);
    }
}
