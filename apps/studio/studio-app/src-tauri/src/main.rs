// Keeps release builds on Windows from opening a console behind the window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Held for the process lifetime so a configured file layer flushes.
    let _logging = match studio_logging::init_from_env(None) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("studio-app: could not initialize logging: {error}");
            std::process::exit(1);
        }
    };

    studio_app_lib::run();
}
