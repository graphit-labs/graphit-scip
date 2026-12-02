//! Container entrypoint: prepares `/workspace` (an overlay of `/source`, a copy of it, or
//! what the caller mounted), the cache, project-state and output directories, then runs
//! `graphit-scip-run` as the requested user, or as the current one when none is requested.
//!
//! Workspace modes:
//! - `GRAPHIT_SCIP_OVERLAY=1`: an OverlayFS of `/source` at `/workspace`, writes in
//!   `/overlay`. Mounting needs root, `SYS_ADMIN` and an AppArmor profile that allows it.
//! - `GRAPHIT_SCIP_WORKSPACE=copy`: `/source` is copied into the (empty, writable)
//!   `/workspace`, such as a size-limited tmpfs. Needs no privilege: Graphit's indexing
//!   workers run images this way, as an unprivileged user with every capability dropped,
//!   no network and a read-only root file system.
//! - neither: the caller prepared a writable `/workspace`.

/// The identity to switch to: `/output`'s owner with `GRAPHIT_SCIP_OWNER=output-mount`,
/// `GRAPHIT_SCIP_UID` and `GRAPHIT_SCIP_GID`, or none (stay the current user).
#[cfg(target_os = "linux")]
fn identity() -> Result<Option<(u32, u32)>, String> {
    use std::os::unix::fs::MetadataExt;
    match std::env::var("GRAPHIT_SCIP_OWNER") {
        Ok(mode) if mode == "output-mount" => {
            let output = std::fs::metadata("/output").map_err(|e| format!("read /output: {e}"))?;
            Ok(Some((output.uid(), output.gid())))
        }
        Ok(_) => Err("GRAPHIT_SCIP_OWNER must be output-mount when present".into()),
        Err(_) => {
            let uid = std::env::var_os("GRAPHIT_SCIP_UID");
            let gid = std::env::var_os("GRAPHIT_SCIP_GID");
            if uid.is_none() && gid.is_none() {
                return Ok(None);
            }
            let id = |name: &str| {
                std::env::var(name)
                    .ok()
                    .and_then(|value| value.parse().ok())
                    .ok_or_else(|| format!("{name} must be a numeric UID/GID"))
            };
            Ok(Some((id("GRAPHIT_SCIP_UID")?, id("GRAPHIT_SCIP_GID")?)))
        }
    }
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), String> {
    use std::{
        env, fs,
        os::unix::{fs::chown, process::CommandExt},
        path::Path,
        process::Command,
    };

    let identity = identity()?;
    let owner = |directory: &str| -> Result<(), String> {
        if let Some((uid, gid)) = identity {
            chown(directory, Some(uid), Some(gid))
                .map_err(|e| format!("set ownership of {directory}: {e}"))?;
        }
        Ok(())
    };
    let overlay = env::var_os("GRAPHIT_SCIP_OVERLAY").is_some_and(|v| v == "1");
    let copy = match env::var("GRAPHIT_SCIP_WORKSPACE") {
        Ok(mode) if mode == "copy" => true,
        Ok(_) => return Err("GRAPHIT_SCIP_WORKSPACE must be copy when present".into()),
        Err(_) => false,
    };
    if overlay && copy {
        return Err("GRAPHIT_SCIP_OVERLAY and GRAPHIT_SCIP_WORKSPACE exclude each other".into());
    }
    if overlay {
        for directory in ["/overlay/upper", "/overlay/work"] {
            fs::create_dir_all(directory).map_err(|e| format!("create {directory}: {e}"))?;
            owner(directory)?;
        }
        fs::create_dir_all("/workspace").map_err(|e| format!("create /workspace: {e}"))?;
        let status = Command::new("mount")
            .args(["-t", "overlay", "overlay", "-o"])
            .arg("lowerdir=/source,upperdir=/overlay/upper,workdir=/overlay/work")
            .arg("/workspace")
            .status()
            .map_err(|e| format!("mount overlay: {e}"))?;
        if !status.success() {
            return Err(format!("mount overlay failed: {status}"));
        }
    }
    if copy {
        graphit_scip_tools::workspace::copy_tree(Path::new("/source"), Path::new("/workspace"))
            .map_err(|e| format!("copy /source into /workspace: {e}"))?;
        // No overlay to hold build state: keep it in the cache directory.
        fs::create_dir_all("/cache/project").map_err(|e| format!("create /cache/project: {e}"))?;
    }
    let project = graphit_scip_tools::dispatch::project_state();
    for directory in [
        Path::new("/cache/home"),
        Path::new("/cache/tmp"),
        Path::new("/cache/xdg-cache"),
        Path::new("/cache/xdg-config"),
        project,
        Path::new("/output"),
    ] {
        fs::create_dir_all(directory)
            .map_err(|e| format!("create {}: {e}", directory.display()))?;
        // Docker Desktop bind mounts can reject chown while already mapping the identity.
        if let Some((uid, gid)) = identity {
            let _ = chown(directory, Some(uid), Some(gid));
        }
    }
    let mut command = match identity {
        Some((uid, gid)) => {
            let mut command = Command::new("setpriv");
            command
                .args(["--no-new-privs", "--bounding-set=-all", "--reuid"])
                .arg(uid.to_string())
                .arg("--regid")
                .arg(gid.to_string())
                .args(["--clear-groups", "/usr/local/bin/graphit-scip-run"]);
            command
        }
        // Already the user to run as (the caller set `--user` and dropped privileges).
        None => Command::new("/usr/local/bin/graphit-scip-run"),
    };
    let error = command
        .args(env::args_os().skip(1))
        .env("HOME", "/cache/home")
        .env("TMPDIR", "/cache/tmp")
        .env("XDG_CACHE_HOME", "/cache/xdg-cache")
        .env("XDG_CONFIG_HOME", "/cache/xdg-config")
        .current_dir("/workspace")
        .exec();
    Err(format!("execute dispatcher: {error}"))
}

#[cfg(not(target_os = "linux"))]
fn run() -> Result<(), String> {
    Err("the container entrypoint requires Linux".into())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
