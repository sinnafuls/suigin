//! Stands in for the Roblox client in `tests/end_to_end.rs`. Writes its only
//! argument to `<exe>.args`, then waits to be closed, for a minute at most.

use std::time::Duration;

fn main() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let partial = exe.with_extension("partial");
    std::fs::write(&partial, std::env::args().nth(1).unwrap_or_default())?;
    std::fs::rename(partial, exe.with_extension("args"))?;
    std::thread::sleep(Duration::from_secs(60));
    Ok(())
}
