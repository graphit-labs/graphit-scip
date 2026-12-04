//! `filter-clang-compdb INPUT OUTPUT`: translate a host compilation database's paths under
//! `GRAPHIT_SCIP_HOST_ROOT` into `GRAPHIT_SCIP_WORKSPACE_DIR` (default `/workspace`).
use graphit_scip_tools::compdb;
use std::{ffi::OsString, path::PathBuf};

const USAGE: &str = "usage: filter-clang-compdb INPUT OUTPUT";

fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let (Some(input), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    let (input, output) = (PathBuf::from(input), PathBuf::from(output));
    let root = std::env::var("GRAPHIT_SCIP_HOST_ROOT")
        .map_err(|_| "GRAPHIT_SCIP_HOST_ROOT is required")?;
    let bytes = std::fs::read(&input).map_err(|e| format!("read {}: {e}", input.display()))?;
    let commands = compdb::parse_commands(&bytes).map_err(|e| e.to_string())?;
    let workspace = std::env::var("GRAPHIT_SCIP_WORKSPACE_DIR");
    let workspace = workspace.as_deref().unwrap_or("/workspace");
    let commands = compdb::transform(commands, &root, workspace).map_err(|e| e.to_string())?;
    std::fs::write(&output, compdb::serialize(&commands))
        .map_err(|e| format!("write {}: {e}", output.display()))
}

fn main() {
    if let Err(error) = run(std::env::args_os().skip(1)) {
        eprintln!("Graphit: {error}");
        std::process::exit(2);
    }
}
