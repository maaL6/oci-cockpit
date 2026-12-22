pub mod commands;
pub mod config;
pub mod env;
pub mod runner;
pub mod sessions;
pub mod start;
pub mod term;
pub mod tickets;

use tauri::Manager;

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let paths = app.path();
            app.manage(commands::Cockpit::new(paths.app_config_dir()?, paths.home_dir()?)?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::boot,
            commands::list_tickets,
            commands::live_sessions,
            commands::ticket_detail,
            commands::env_status,
            commands::start_ticket,
            commands::status_options,
            commands::change_status,
            commands::open_session,
            commands::term_attach,
            commands::term_write,
            commands::term_resize,
            commands::term_close,
            commands::copy_text,
            commands::open_link,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Cockpit");
}
