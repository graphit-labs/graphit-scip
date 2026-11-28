//! Release metadata for the image workflow.
use graphit_scip_tools::release::{self, Error};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn images(root: &Path, names: &[&str]) {
    for name in names {
        let path = root.join("images").join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("Dockerfile"), b"FROM scratch\n").unwrap();
    }
}
fn families(metadata: &Value) -> Vec<&str> {
    metadata["matrix"]["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["family"].as_str().unwrap())
        .collect()
}

#[test]
fn stable_tags_platforms_and_sorted_families() {
    let f = tempfile::tempdir().unwrap();
    let root = f.path().join("images");
    assert_eq!(release::prepare("1.2.3", &root).unwrap_err(), Error::Images);
    fs::create_dir(&root).unwrap();
    assert_eq!(release::prepare("1.2.3", &root).unwrap_err(), Error::Empty);
    images(f.path(), &["ruby", "future-language", "clang", "go"]);
    fs::create_dir(root.join("no-dockerfile")).unwrap();
    for tag in ["0.0.0", "v0.2.1"] {
        let json: Value =
            serde_json::from_str(&release::prepare(tag, &root).unwrap().json()).unwrap();
        assert_eq!(json["patch"], tag.trim_start_matches('v'));
        assert_eq!(families(&json), ["clang", "future-language", "go", "ruby"]);
        for row in json["matrix"]["include"].as_array().unwrap() {
            let amd64_only = matches!(row["family"].as_str().unwrap(), "clang" | "ruby");
            assert_eq!(row["platforms"] == "linux/amd64", amd64_only);
        }
        assert!(
            json["tags"]
                .as_str()
                .unwrap()
                .ends_with("type=raw,value=v1\ntype=raw,value=latest")
        );
    }
    for tag in [
        "",
        "v",
        "v01.2.3",
        "1.2",
        "1.2.3.4",
        "1.2.3-rc.1",
        "1.2.3+build",
        " 1.2.3",
    ] {
        assert_eq!(
            release::prepare(tag, &root).unwrap_err(),
            Error::Tag,
            "{tag}"
        );
    }
}

#[test]
fn cli_prints_json_and_appends_github_output() {
    let f = tempfile::tempdir().unwrap();
    images(f.path(), &["clang", "typescript"]);
    let output_file = f.path().join("github-output");
    fs::write(&output_file, b"existing=unchanged\n").unwrap();
    let run = |tag: &str| {
        Command::new(env!("CARGO_BIN_EXE_release-metadata"))
            .current_dir(f.path())
            .env("RELEASE_TAG", tag)
            .env("GITHUB_OUTPUT", &output_file)
            .output()
            .unwrap()
    };
    let rejected = run("1.2.3\nSECRET=bad");
    assert_eq!(rejected.status.code(), Some(2));
    assert_eq!(fs::read(&output_file).unwrap(), b"existing=unchanged\n");
    let output = run("v0.2.1");
    assert!(output.status.success());
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        (metadata["minor"].as_str(), metadata["major"].as_str()),
        (Some("0.2"), Some("0"))
    );
    let contents = fs::read_to_string(&output_file).unwrap();
    let lines: Vec<_> = contents.lines().collect();
    assert_eq!(lines[0], "existing=unchanged");
    let matrix: Value = serde_json::from_str(lines[1].strip_prefix("matrix=").unwrap()).unwrap();
    assert_eq!(matrix, metadata["matrix"]);
    assert_eq!(lines[2], "tags<<GRAPHIT_SCIP_RELEASE_TAGS");
    assert_eq!(lines[3..lines.len() - 1].join("\n"), metadata["tags"]);
    assert_eq!(lines.last().unwrap(), &"GRAPHIT_SCIP_RELEASE_TAGS");
}

#[test]
fn repository_images_are_all_released() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("images");
    let json: Value =
        serde_json::from_str(&release::prepare("v1.0.0", &root).unwrap().json()).unwrap();
    assert_eq!(
        families(&json),
        [
            "clang",
            "dart",
            "dotnet",
            "go",
            "java",
            "php",
            "python",
            "ruby",
            "rust",
            "typescript"
        ]
    );
}
