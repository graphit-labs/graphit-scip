//! Print release metadata for `RELEASE_TAG` and append it to `GITHUB_OUTPUT` when set.
use graphit_scip_tools::release;
use std::{io::Write, path::Path};

fn run() -> Result<(), String> {
    let tag = std::env::var("RELEASE_TAG").map_err(|_| "RELEASE_TAG is required")?;
    let metadata = release::prepare(&tag, Path::new("images")).map_err(|e| e.to_string())?;
    if let Some(output) = std::env::var_os("GITHUB_OUTPUT") {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(output)
            .and_then(|mut file| file.write_all(metadata.github_output().as_bytes()))
            .map_err(|e| format!("write GITHUB_OUTPUT: {e}"))?;
    }
    println!("{}", metadata.json());
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Graphit: {error}");
        std::process::exit(2);
    }
}
