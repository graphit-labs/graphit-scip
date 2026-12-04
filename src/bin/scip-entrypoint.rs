//! The image entrypoint (`graphit-scip-index`): prepares the workspace, the cache, project-state
//! and output directories, then runs the dispatcher (`graphit-scip-run`, installed beside it)
//! as the requested user, or as the current one when none is requested.
//!
//! Directories come from `GRAPHIT_SCIP_{SOURCE,WORKSPACE,CACHE,PROJECT,OUTPUT}_DIR` and default
//! to the container mounts (`/source`, `/workspace`, `/cache`, `/cache/project`, `/output`).
//! The workspace is prepared one of three ways:
//! - `GRAPHIT_SCIP_OVERLAY=1`: an OverlayFS of the source at the workspace, with writes in
//!   `/overlay`. Mounting needs root, `SYS_ADMIN` and an AppArmor profile that allows it.
//! - `GRAPHIT_SCIP_WORKSPACE=copy`: the source is copied into the empty workspace. Needs no
//!   privilege: a `graphit` daemon runs the entrypoint this way as a local command.
//! - neither: the caller prepared a writable workspace.
//!
//! `graphit-scip-index --record-environment`, run once when an image is built, records the
//! image's environment; each run adds it under its caller's (see `environment`).

/// The identity to switch to: `/output`'s owner with `GRAPHIT_SCIP_OWNER=output-mount`,
/// `GRAPHIT_SCIP_UID` and `GRAPHIT_SCIP_GID`, or none (stay the current user).
#[cfg(unix)]
fn identity(output: &std::path::Path) -> Result<Option<(u32, u32)>, String> {
    use std::os::unix::fs::MetadataExt;
    match std::env::var("GRAPHIT_SCIP_OWNER") {
        Ok(mode) if mode == "output-mount" => {
            let output =
                std::fs::metadata(output).map_err(|e| format!("read {}: {e}", output.display()))?;
            Ok(Some((output.uid(), output.gid())))
        }
        Ok(_) => Err("GRAPHIT_SCIP_OWNER must be output-mount when present".into()),
        Err(_) => {
            if std::env::var_os("GRAPHIT_SCIP_UID").is_none()
                && std::env::var_os("GRAPHIT_SCIP_GID").is_none()
            {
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

#[cfg(unix)]
fn run() -> Result<(), String> {
    use graphit_scip_tools::{dispatch::Layout, environment, workspace};
    use std::{
        env, fs,
        os::unix::{fs::chown, process::CommandExt},
        path::Path,
        process::Command,
    };

    let executable = env::current_exe().map_err(|e| format!("locate the entrypoint: {e}"))?;
    let recorded = environment::file(&executable).ok_or("locate the image environment")?;
    if env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--record-environment")
    {
        return environment::record(&recorded, env::vars_os())
            .map_err(|e| format!("record {}: {e}", recorded.display()));
    }
    let overlay = env::var_os("GRAPHIT_SCIP_OVERLAY").is_some_and(|v| v == "1");
    let copy = match env::var("GRAPHIT_SCIP_WORKSPACE") {
        Ok(mode) if mode == "copy" => true,
        Ok(_) => return Err("GRAPHIT_SCIP_WORKSPACE must be copy when present".into()),
        Err(_) => false,
    };
    if overlay && copy {
        return Err("GRAPHIT_SCIP_OVERLAY and GRAPHIT_SCIP_WORKSPACE exclude each other".into());
    }
    let layout = Layout::from_env(copy)
        .map_err(|_| "GRAPHIT_SCIP_*_DIR must be absolute paths".to_string())?;
    let identity = identity(&layout.output)?;
    if overlay {
        for directory in ["/overlay/upper", "/overlay/work"] {
            fs::create_dir_all(directory).map_err(|e| format!("create {directory}: {e}"))?;
            if let Some((uid, gid)) = identity {
                chown(directory, Some(uid), Some(gid))
                    .map_err(|e| format!("set ownership of {directory}: {e}"))?;
            }
        }
        fs::create_dir_all(&layout.workspace)
            .map_err(|e| format!("create {}: {e}", layout.workspace.display()))?;
        let mut options = std::ffi::OsString::from("lowerdir=");
        options.push(&layout.source);
        options.push(",upperdir=/overlay/upper,workdir=/overlay/work");
        let status = Command::new("mount")
            .args(["-t", "overlay", "overlay", "-o"])
            .arg(options)
            .arg(&layout.workspace)
            .status()
            .map_err(|e| format!("mount overlay: {e}"))?;
        if !status.success() {
            return Err(format!("mount overlay failed: {status}"));
        }
    }
    if copy {
        fs::create_dir_all(&layout.workspace)
            .map_err(|e| format!("create {}: {e}", layout.workspace.display()))?;
        workspace::copy_tree(
            &layout.source,
            &layout.workspace,
            &[&layout.cache, &layout.project, &layout.output],
        )
        .map_err(|e| {
            format!(
                "copy {} into {}: {e}",
                layout.source.display(),
                layout.workspace.display()
            )
        })?;
    }
    let home = layout.cache.join("home");
    let tmp = layout.cache.join("tmp");
    let xdg_cache = layout.cache.join("xdg-cache");
    let xdg_config = layout.cache.join("xdg-config");
    for directory in [
        home.as_path(),
        &tmp,
        &xdg_cache,
        &xdg_config,
        &layout.project,
        &layout.output,
    ] {
        fs::create_dir_all(directory)
            .map_err(|e| format!("create {}: {e}", directory.display()))?;
        // Docker Desktop bind mounts can reject chown while already mapping the identity.
        if let Some((uid, gid)) = identity {
            let _ = chown(directory, Some(uid), Some(gid));
        }
    }
    let dispatcher = executable.with_file_name("graphit-scip-run");
    let image = environment::load(&recorded)
        .and_then(|recorded| environment::overlay(&recorded, |key| env::var_os(key)))
        .map_err(|e| format!("read {}: {e}", recorded.display()))?;
    let mut command = match identity {
        Some((uid, gid)) => {
            let mut command = Command::new("setpriv");
            command
                .args(["--no-new-privs", "--bounding-set=-all", "--reuid"])
                .arg(uid.to_string())
                .arg("--regid")
                .arg(gid.to_string())
                .arg("--clear-groups")
                .arg(&dispatcher);
            command
        }
        // Already the user to run as (a local command, or a container run with `--user`).
        None => Command::new(&dispatcher),
    };
    let directories: [(&str, &Path); 8] = [
        ("HOME", &home),
        ("TMPDIR", &tmp),
        ("XDG_CACHE_HOME", &xdg_cache),
        ("XDG_CONFIG_HOME", &xdg_config),
        ("GRAPHIT_SCIP_WORKSPACE_DIR", &layout.workspace),
        ("GRAPHIT_SCIP_CACHE_DIR", &layout.cache),
        ("GRAPHIT_SCIP_PROJECT_DIR", &layout.project),
        ("GRAPHIT_SCIP_OUTPUT_DIR", &layout.output),
    ];
    let error = command
        .args(env::args_os().skip(1))
        .envs(image)
        .envs(directories)
        .current_dir(&layout.workspace)
        .exec();
    Err(format!("execute {}: {error}", dispatcher.display()))
}

#[cfg(not(unix))]
fn run() -> Result<(), String> {
    Err("the SCIP entrypoint requires a Unix system".into())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
