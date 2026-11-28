//! `filter-clang-compdb INPUT OUTPUT [--allowlist FILE]`: translate a host compilation
//! database into /workspace paths using `GRAPHIT_SCIP_HOST_ROOT`.
use graphit_scip_tools::compdb;
use std::{ffi::OsString, path::PathBuf};

const USAGE: &str = "usage: filter-clang-compdb INPUT OUTPUT [--allowlist FILE]";

fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let input = PathBuf::from(args.next().ok_or(USAGE)?);
    let output = PathBuf::from(args.next().ok_or(USAGE)?);
    let mut allowlist = PathBuf::from("/cache/graphit-allowed-files.json");
    match (args.next(), args.next()) {
        (None, _) => {}
        (Some(flag), Some(path)) if flag == "--allowlist" => allowlist = path.into(),
        _ => return Err(USAGE.into()),
    }
    let root = std::env::var("GRAPHIT_SCIP_HOST_ROOT")
        .map_err(|_| "GRAPHIT_SCIP_HOST_ROOT is required")?;
    let bytes = std::fs::read(&input).map_err(|e| format!("read {}: {e}", input.display()))?;
    let commands = compdb::parse_commands(&bytes).map_err(|e| e.to_string())?;
    // A missing allowlist keeps every entry.
    let allowed = match std::fs::read(&allowlist) {
        Ok(bytes) => Some(compdb::parse_allowlist(&bytes).map_err(|e| e.to_string())?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("read {}: {error}", allowlist.display())),
    };
    let (commands, unresolved) =
        compdb::transform(commands, &root, allowed).map_err(|e| e.to_string())?;
    std::fs::write(&output, compdb::serialize(&commands))
        .map_err(|e| format!("write {}: {e}", output.display()))?;
    if unresolved > 0 {
        eprintln!(
            "Graphit: kept {unresolved} compilation entries whose source is outside the host root"
        );
    }
    Ok(())
}

fn main() {
    if let Err(error) = run(std::env::args_os().skip(1)) {
        eprintln!("Graphit: {error}");
        std::process::exit(2);
    }
}
