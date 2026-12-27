//! Stands in for the client in tests. It writes its arguments, one per line, to
//! `<exe>.args`, then stays alive while `<exe>.hang` exists.

use std::time::Duration;

fn main() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let arguments: String = std::env::args().skip(1).map(|a| a + "\n").collect();
    let partial = exe.with_extension("partial");
    std::fs::write(&partial, arguments)?;
    std::fs::rename(partial, exe.with_extension("args"))?;
    // Bounded, so that a failed test leaves no process behind for long.
    for _ in 0..3000 {
        if !exe.with_extension("hang").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}
