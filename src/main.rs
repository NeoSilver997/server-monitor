fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match server_watcher::cli::dispatch(args) {
        server_watcher::cli::Action::Gui => {
            #[cfg(windows)]
            if let Err(err) = detach_console() {
                eprintln!("failed to detach console: {err}");
            }
            if let Err(err) = server_watcher::gui::run() {
                eprintln!("gui failed: {err}");
                std::process::exit(1);
            }
        }

        server_watcher::cli::Action::Exit(code) => std::process::exit(code),
    }
}

#[cfg(windows)]
fn detach_console() -> std::io::Result<()> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn FreeConsole() -> i32;
        fn GetConsoleWindow() -> *mut c_void;
    }

    unsafe {
        if GetConsoleWindow().is_null() {
            return Ok(());
        }
        if FreeConsole() == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}
