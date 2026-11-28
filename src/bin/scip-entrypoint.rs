//! Container entrypoint: optionally mounts a writable overlay of /source at /workspace,
//! prepares the cache, project-state and output directories, then runs `graphit-scip-run`
//! as the host user.

/// The identity to run as: `/output`'s owner with `GRAPHIT_SCIP_OWNER=output-mount`,
/// otherwise `GRAPHIT_SCIP_UID` and `GRAPHIT_SCIP_GID`.
#[cfg(target_os = "linux")]
fn identity() -> Result<(u32, u32), String> {
    use std::os::unix::fs::MetadataExt;
    match std::env::var("GRAPHIT_SCIP_OWNER") {
        Ok(mode) if mode == "output-mount" => {
            let output = std::fs::metadata("/output").map_err(|e| format!("read /output: {e}"))?;
            Ok((output.uid(), output.gid()))
        }
        Ok(_) => Err("GRAPHIT_SCIP_OWNER must be output-mount when present".into()),
        Err(_) => {
            let id = |name: &str| {
                std::env::var(name)
                    .ok()
                    .and_then(|value| value.parse().ok())
                    .ok_or_else(|| format!("{name} must be a numeric UID/GID"))
            };
            Ok((id("GRAPHIT_SCIP_UID")?, id("GRAPHIT_SCIP_GID")?))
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

    let (uid, gid) = identity()?;
    if env::var_os("GRAPHIT_SCIP_OVERLAY").is_some_and(|v| v == "1") {
        for directory in ["/overlay/upper", "/overlay/work"] {
            fs::create_dir_all(directory).map_err(|e| format!("create {directory}: {e}"))?;
            chown(directory, Some(uid), Some(gid))
                .map_err(|e| format!("set ownership of {directory}: {e}"))?;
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
        let _ = chown(directory, Some(uid), Some(gid));
    }
    let error = Command::new("setpriv")
        .args(["--no-new-privs", "--bounding-set=-all", "--reuid"])
        .arg(uid.to_string())
        .arg("--regid")
        .arg(gid.to_string())
        .args(["--clear-groups", "/usr/local/bin/graphit-scip-run"])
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
