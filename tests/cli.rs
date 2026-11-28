//! The filter-clang-compdb executable.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn filter(directory: &Path, root: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_filter-clang-compdb"));
    command
        .current_dir(directory)
        .args(["in.json", "out.json", "--allowlist", "allowed.json"])
        .env_remove("GRAPHIT_SCIP_HOST_ROOT");
    if let Some(root) = root {
        command.env("GRAPHIT_SCIP_HOST_ROOT", root);
    }
    command.output().unwrap()
}
fn output(directory: &Path) -> Value {
    serde_json::from_slice(&fs::read(directory.join("out.json")).unwrap()).unwrap()
}

#[test]
fn selects_and_translates_without_touching_input_or_running_commands() {
    let f = tempfile::tempdir().unwrap();
    let source = br#"[{"directory":"/host/project","file":"src/a.c","command":"touch SHOULD_NEVER_EXIST","foreign":42},{"directory":"/host/project","file":"src/skip.c"},{"directory":"/elsewhere","file":"generated.c"}]"#;
    fs::write(f.path().join("in.json"), source).unwrap();
    fs::write(f.path().join("allowed.json"), br#"["src/a.c"]"#).unwrap();
    let result = filter(f.path(), Some("/host/project"));
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read(f.path().join("in.json")).unwrap(), source);
    assert!(!f.path().join("SHOULD_NEVER_EXIST").exists());
    assert!(String::from_utf8_lossy(&result.stderr).contains("kept 1 "));
    let out = output(f.path());
    assert_eq!(out.as_array().unwrap().len(), 2);
    assert_eq!(out[0]["file"], "/workspace/src/a.c");
    assert_eq!(out[0]["foreign"], 42);
    assert_eq!(out[1]["file"], "generated.c");
}

#[test]
fn windows_root_uses_the_allowlist_spelling() {
    let f = tempfile::tempdir().unwrap();
    let source = serde_json::to_vec(&json!([{
        "directory": r"C:\Work",
        "file": "STRASSE.cpp",
        "command": "clang -c straße.cpp",
    }]))
    .unwrap();
    fs::write(f.path().join("in.json"), &source).unwrap();
    fs::write(f.path().join("allowed.json"), r#"["Straße.cpp"]"#).unwrap();
    assert!(filter(f.path(), Some(r"C:\Work")).status.success());
    let out = output(f.path());
    assert_eq!(out[0]["file"], "/workspace/Straße.cpp");
    assert_eq!(out[0]["command"], "clang -c Straße.cpp");
}

#[test]
fn missing_allowlist_keeps_everything_and_errors_leave_output_alone() {
    let f = tempfile::tempdir().unwrap();
    fs::write(f.path().join("in.json"), br#"[{"file":"/host/a.c"}]"#).unwrap();
    assert!(filter(f.path(), Some("/host")).status.success());
    assert_eq!(output(f.path())[0]["file"], "/workspace/a.c");
    for (allowlist, root) in [
        (None, None),
        (Some("[1]"), Some("/host")),
        (None, Some("relative")),
    ] {
        if let Some(allowlist) = allowlist {
            fs::write(f.path().join("allowed.json"), allowlist).unwrap();
        }
        fs::write(f.path().join("out.json"), b"sentinel").unwrap();
        let result = filter(f.path(), root);
        assert_eq!(result.status.code(), Some(2));
        assert_eq!(fs::read(f.path().join("out.json")).unwrap(), b"sentinel");
        let _ = fs::remove_file(f.path().join("allowed.json"));
    }
}
