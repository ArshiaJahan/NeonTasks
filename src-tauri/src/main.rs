// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // "Run as admin" relaunches the app elevated: wait for the old instance to close first,
    // so the single-instance guard doesn't hand us back to it.
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--wait-for") {
        if let Some(pid) = args.get(i + 1).and_then(|p| p.parse::<u32>().ok()) {
            neontasks_lib::wait_for_exit(pid);
        }
    }
    neontasks_lib::run()
}
