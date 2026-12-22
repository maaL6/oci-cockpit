pub mod config;
pub mod env;
pub mod runner;
pub mod sessions;
pub mod start;
pub mod term;
pub mod tickets;

pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running Cockpit");
}
