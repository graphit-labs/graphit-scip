use graphit_scip_tools::compdb::{self, FilterError};
use serde_json::{Value, json, value::RawValue};
use std::collections::BTreeMap;

#[test]
fn golden_cases_and_cross_platform_edges() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/compdb-golden.json")).unwrap();
    for (index, case) in cases.into_iter().enumerate() {
        let source = serde_json::to_vec(&case["commands"]).unwrap();
        let commands = compdb::parse_commands(&source).unwrap();
        let actual =
            compdb::transform(commands, case["root"].as_str().unwrap(), "/workspace").unwrap();
        let actual: Value = serde_json::from_slice(&compdb::serialize(&actual)).unwrap();
        assert_eq!(actual, case["output"], "case {index}");
    }
}
#[test]
fn malformed_input_and_relative_root_are_rejected() {
    for bytes in [b"null".as_slice(), b"{}", b"[", b"[] trailing", b"[1]"] {
        assert_eq!(
            compdb::parse_commands(bytes).unwrap_err(),
            FilterError::InvalidJson
        );
    }
    assert_eq!(
        compdb::transform(vec![], "relative", "/workspace").unwrap_err(),
        FilterError::InvalidRoot
    );
    assert_eq!(
        compdb::transform(vec![], "/host", "workspace").unwrap_err(),
        FilterError::InvalidWorkspace
    );
}
#[test]
fn windows_root_matches_case_insensitively_and_keeps_the_source_spelling() {
    let source = serde_json::to_vec(&json!([{
        "directory": r"c:\WORK",
        "file": "Straße.cpp",
        "command": r"clang -Ic:\work\include -c Straße.cpp",
    }]))
    .unwrap();
    let commands = compdb::parse_commands(&source).unwrap();
    let out = compdb::transform(commands, r"C:\Work", "/workspace").unwrap();
    let out: Value = serde_json::from_slice(&compdb::serialize(&out)).unwrap();
    assert_eq!(out[0]["directory"], "/workspace");
    assert_eq!(out[0]["file"], "/workspace/Straße.cpp");
    assert_eq!(
        out[0]["command"],
        "clang -I/workspace/include -c Straße.cpp"
    );
}
#[test]
fn arbitrary_integers_and_literal_serde_markers_keep_data_identity() {
    let raw=br#"[{"huge":184467440737095516161234567890,"foreign":{"$serde_json::private::Number":"123"},"numeric":{"$serde_json::private::Number":123},"$serde_json::private::Number":"456","array":[{"$serde_json::private::Number":"789"}],"arguments":["clang",{"$serde_json::private::Number":"789"},184467440737095516161234567890]}]"#;
    let commands = compdb::parse_commands(raw).unwrap();
    let commands = compdb::transform(commands, "/host", "/workspace").unwrap();
    let output = compdb::serialize(&commands);
    let fields: Vec<BTreeMap<String, &RawValue>> = serde_json::from_slice(&output).unwrap();
    assert_eq!(fields[0]["huge"].get(), "184467440737095516161234567890");
    assert_eq!(
        fields[0]["foreign"].get(),
        r#"{"$serde_json::private::Number":"123"}"#
    );
    assert_eq!(
        fields[0]["numeric"].get(),
        r#"{"$serde_json::private::Number":123}"#
    );
    assert_eq!(fields[0]["$serde_json::private::Number"].get(), r#""456""#);
    assert_eq!(
        fields[0]["array"].get(),
        r#"[{"$serde_json::private::Number":"789"}]"#
    );
    assert_eq!(
        fields[0]["arguments"].get(),
        r#"["clang",{"$serde_json::private::Number":"789"},184467440737095516161234567890]"#
    );
    let leading = br#"[{"$serde_json::private::Number":"123","extra":true}]"#;
    let parsed = compdb::parse_commands(leading).unwrap();
    let output = compdb::serialize(&parsed);
    let fields: Vec<BTreeMap<String, &RawValue>> = serde_json::from_slice(&output).unwrap();
    assert_eq!(fields[0]["$serde_json::private::Number"].get(), r#""123""#);
    assert_eq!(fields[0]["extra"].get(), "true");
}

#[test]
fn a_local_workspace_replaces_the_container_path() {
    let source = serde_json::to_vec(&json!([{
        "directory": "/repo/build",
        "file": "../src/a.c",
        "arguments": ["clang", "-I/repo/include", "-c", "/repo/src/a.c"],
        "command": "clang -I/repo/include -c ../src/a.c",
    }, {
        "directory": "/tmp/job/workspace-1",
        "file": "/tmp/job/workspace-1/kept.c",
    }]))
    .unwrap();
    let commands = compdb::parse_commands(&source).unwrap();
    let out = compdb::transform(commands, "/repo", "/tmp/job/workspace-1/").unwrap();
    let out: Value = serde_json::from_slice(&compdb::serialize(&out)).unwrap();
    assert_eq!(out[0]["directory"], "/tmp/job/workspace-1/build");
    assert_eq!(out[0]["file"], "/tmp/job/workspace-1/src/a.c");
    assert_eq!(
        out[0]["arguments"],
        json!([
            "clang",
            "-I/tmp/job/workspace-1/include",
            "-c",
            "/tmp/job/workspace-1/src/a.c"
        ])
    );
    assert_eq!(
        out[0]["command"],
        "clang -I/tmp/job/workspace-1/include -c ../src/a.c"
    );
    assert_eq!(out[1]["file"], "/tmp/job/workspace-1/kept.c");
}
