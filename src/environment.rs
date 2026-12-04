//! The image's own environment (toolchain `PATH`, `JAVA_HOME`, `GOTOOLCHAIN`, the family,
//! …), recorded when the image is built, so the entrypoint has it even when its caller
//! replaced the environment: a `graphit` daemon that runs the entrypoint as a local command
//! gives it only its own minimal environment.
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

/// Per-session variables that are never recorded.
const SESSION: [&str; 8] = [
    "HOME", "HOSTNAME", "PWD", "OLDPWD", "SHLVL", "_", "TERM", "TMPDIR",
];

/// Where an installed entrypoint keeps the record:
/// `<executable directory>/../share/graphit-scip/environment.json`
/// (`/usr/local/share/graphit-scip/environment.json` in the images).
pub fn file(executable: &Path) -> Option<PathBuf> {
    Some(
        executable
            .parent()?
            .parent()?
            .join("share/graphit-scip/environment.json"),
    )
}

/// Writes `variables`, without per-session ones and non-UTF-8 entries, as a JSON object.
pub fn record(
    path: &Path,
    variables: impl Iterator<Item = (OsString, OsString)>,
) -> io::Result<()> {
    let recorded: BTreeMap<String, String> = variables
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(key, _)| !SESSION.contains(&key.as_str()))
        .collect();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(
        path,
        serde_json::to_vec_pretty(&recorded).map_err(io::Error::other)?,
    )
}

/// Reads a record; a missing file is an empty record.
pub fn load(path: &Path) -> io::Result<BTreeMap<String, String>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error),
    }
}

/// The variables a run sets on top of `current` (the caller's environment): the record's
/// `PATH` directories first, then the caller's that it lacks; every other recorded variable
/// only where the caller has none, so the caller's settings win.
pub fn overlay(
    recorded: &BTreeMap<String, String>,
    current: impl Fn(&str) -> Option<OsString>,
) -> io::Result<Vec<(OsString, OsString)>> {
    let mut variables = Vec::new();
    for (key, value) in recorded {
        if key == "PATH" {
            let mut entries: Vec<PathBuf> = std::env::split_paths(value).collect();
            if let Some(caller) = current("PATH") {
                for entry in std::env::split_paths(&caller) {
                    if !entries.contains(&entry) {
                        entries.push(entry);
                    }
                }
            }
            let path = std::env::join_paths(entries).map_err(io::Error::other)?;
            variables.push(("PATH".into(), path));
        } else if current(key).is_none() {
            variables.push((key.into(), value.into()));
        }
    }
    Ok(variables)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_round_trips_without_session_variables_and_overlays_under_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("share/graphit-scip/environment.json");
        let separator = if cfg!(windows) { ";" } else { ":" };
        let image_path = ["/usr/local/go/bin", "/usr/bin"].join(separator);
        record(
            &path,
            [
                ("PATH", image_path.as_str()),
                ("GOTOOLCHAIN", "local"),
                ("GRAPHIT_SCIP_FAMILY", "go"),
                ("HOME", "/root"),
                ("HOSTNAME", "builder"),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value.into())),
        )
        .unwrap();
        let recorded = load(&path).unwrap();
        assert_eq!(
            recorded.keys().collect::<Vec<_>>(),
            ["GOTOOLCHAIN", "GRAPHIT_SCIP_FAMILY", "PATH"]
        );
        let caller_path = ["/job/bin", "/usr/bin"].join(separator);
        let caller = |key: &str| match key {
            "PATH" => Some(OsString::from(&caller_path)),
            "GRAPHIT_SCIP_FAMILY" => Some("typescript".into()),
            _ => None,
        };
        let variables = overlay(&recorded, caller).unwrap();
        assert_eq!(
            variables,
            [
                (OsString::from("GOTOOLCHAIN"), OsString::from("local")),
                (
                    OsString::from("PATH"),
                    OsString::from(["/usr/local/go/bin", "/usr/bin", "/job/bin"].join(separator))
                ),
            ]
        );
        assert!(load(&dir.path().join("missing.json")).unwrap().is_empty());
        assert_eq!(
            file(Path::new("/usr/local/bin/graphit-scip-index")).unwrap(),
            Path::new("/usr/local/share/graphit-scip/environment.json")
        );
    }
}
