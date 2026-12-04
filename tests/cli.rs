//! The filter-clang-compdb executable.
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn filter_in(directory: &Path, root: Option<&str>, workspace: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_filter-clang-compdb"));
    command
        .current_dir(directory)
        .args(["in.json", "out.json"])
        .env_remove("GRAPHIT_SCIP_HOST_ROOT")
        .env_remove("GRAPHIT_SCIP_WORKSPACE_DIR");
    if let Some(root) = root {
        command.env("GRAPHIT_SCIP_HOST_ROOT", root);
    }
    if let Some(workspace) = workspace {
        command.env("GRAPHIT_SCIP_WORKSPACE_DIR", workspace);
    }
    command.output().unwrap()
}
fn filter(directory: &Path, root: Option<&str>) -> Output {
    filter_in(directory, root, None)
}

#[test]
fn translates_without_touching_input_or_running_commands() {
    let f = tempfile::tempdir().unwrap();
    let source = br#"[{"directory":"/host/project","file":"src/a.c","command":"touch SHOULD_NEVER_EXIST","foreign":42},{"directory":"/elsewhere","file":"generated.c"}]"#;
    fs::write(f.path().join("in.json"), source).unwrap();
    let result = filter(f.path(), Some("/host/project"));
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read(f.path().join("in.json")).unwrap(), source);
    assert!(!f.path().join("SHOULD_NEVER_EXIST").exists());
    let out: Value = serde_json::from_slice(&fs::read(f.path().join("out.json")).unwrap()).unwrap();
    assert_eq!(out.as_array().unwrap().len(), 2);
    assert_eq!(out[0]["directory"], "/workspace");
    assert_eq!(out[0]["file"], "/workspace/src/a.c");
    assert_eq!(out[0]["foreign"], 42);
    assert_eq!(out[1]["file"], "generated.c");
}

#[test]
fn a_local_workspace_directory_is_the_translation_target() {
    let f = tempfile::tempdir().unwrap();
    fs::write(
        f.path().join("in.json"),
        br#"[{"directory":"/host/project","file":"src/a.c"}]"#,
    )
    .unwrap();
    let result = filter_in(f.path(), Some("/host/project"), Some("/work/copy"));
    assert!(result.status.success(), "{result:?}");
    let out: Value = serde_json::from_slice(&fs::read(f.path().join("out.json")).unwrap()).unwrap();
    assert_eq!(out[0]["directory"], "/work/copy");
    assert_eq!(out[0]["file"], "/work/copy/src/a.c");
    let result = filter_in(f.path(), Some("/host/project"), Some("relative"));
    assert_eq!(result.status.code(), Some(2));
}

#[test]
fn errors_leave_output_alone() {
    let f = tempfile::tempdir().unwrap();
    for (input, root) in [
        (r#"[{"file":"/host/a.c"}]"#, None),
        (r#"[{"file":"/host/a.c"}]"#, Some("relative")),
        ("[1]", Some("/host")),
    ] {
        fs::write(f.path().join("in.json"), input).unwrap();
        fs::write(f.path().join("out.json"), b"sentinel").unwrap();
        let result = filter(f.path(), root);
        assert_eq!(result.status.code(), Some(2));
        assert_eq!(fs::read(f.path().join("out.json")).unwrap(), b"sentinel");
    }
}
