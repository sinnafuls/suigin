//! Puts the app icon into the executable.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-changed=assets/suigin.rc");
    println!("cargo::rerun-if-changed=assets/suigin.ico");
    embed_resource::compile_for("assets/suigin.rc", ["suigin-app"], embed_resource::NONE)
        .manifest_optional()?;
    Ok(())
}
