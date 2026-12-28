//! `suigin-service.exe`: installs, runs and removes `SuiginService`.

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    // Keeps a window opened by the app on screen until it was read.
    let pause = args.next().as_deref() == Some("--pause");
    let code = match ram_service::run_command(&command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    };
    if pause {
        println!("Press Enter to close this window.");
        // Nothing depends on what is typed.
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    code
}
