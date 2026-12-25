//! Lets the server build before the web editor has been built.

fn main() -> std::io::Result<()> {
    // The embed macro needs the folder to exist. An empty one embeds nothing.
    std::fs::create_dir_all("../../web/dist")?;
    println!("cargo::rerun-if-changed=../../web/dist");
    println!("cargo::rerun-if-changed=build.rs");
    Ok(())
}
