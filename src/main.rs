fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match server_watcher::cli::dispatch(args) {
        server_watcher::cli::Action::Gui => {
            if let Err(err) = server_watcher::gui::run() {
                eprintln!("gui failed: {err}");
                std::process::exit(1);
            }
        }
        server_watcher::cli::Action::Exit(code) => std::process::exit(code),
    }
}
