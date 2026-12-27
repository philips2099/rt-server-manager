#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backup;
mod core;
mod diagnostics;
mod logs;
mod nginx;
mod php;
mod platform;
mod process;
mod sites;
mod soft;
mod ui;

fn main() {
    if let Err(error) = app::lifecycle::run() {
        app::lifecycle::report_fatal_error(&error);
        std::process::exit(1);
    }
}
