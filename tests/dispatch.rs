use graphit_scip_tools::dispatch::{self, Control, Error, Family, Settings};
use protobuf::Message;
use serde_json::Value;
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::Command,
    sync::{OnceLock, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

static FAKE: OnceLock<PathBuf> = OnceLock::new();
fn fake() -> &'static Path {
    FAKE.get_or_init(|| {
        const SOURCE: &str = include_str!("fixtures/dispatch/fake-tool.rs");
        let mut key = DefaultHasher::new();
        (
            SOURCE,
            include_str!("../rust-toolchain.toml"),
            std::env::consts::OS,
            std::env::consts::ARCH,
        )
            .hash(&mut key);
        let target = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let filename = format!(
            "scip-test-tool-{:016x}{}",
            key.finish(),
            std::env::consts::EXE_SUFFIX
        );
        let binary = target.join(&filename);
        if binary.is_file() {
            return binary;
        }
        fs::create_dir_all(target).unwrap();
        let staged = tempfile::tempdir_in(target).unwrap();
        let source = staged.path().join("fake_tool.rs");
        let output = staged.path().join(filename);
        fs::write(&source, SOURCE).unwrap();
        let compiled = Command::new("rustc")
            .args(["--edition=2024", "-O", "-C", "strip=symbols"])
            .arg(source)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        if let Err(error) = fs::rename(output, &binary) {
            assert!(
                binary.is_file(),
                "could not publish fixture executable: {error}"
            );
        }
        binary
    })
}
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    settings: Settings,
}
impl Fixture {
    fn new(family: Family) -> Self {
        let temp = tempfile::Builder::new()
            .prefix("graphit-dispatch-ação '#{literal}-")
            .tempdir()
            .unwrap();
        // macOS temp_dir may use /var while subprocess cwd resolves /private/var.
        let root = fs::canonicalize(temp.path()).unwrap();
        for name in ["workspace", "cache", "project", "output", "bin"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        fs::write(root.join("bin/.fixture-root"), "").unwrap();
        let settings = Settings {
            family,
            workspace: root.join("workspace"),
            cache: root.join("cache"),
            project: root.join("project"),
            output: root.join("output/index.scip"),
            path: root.join("bin").into_os_string(),
            host_root: None,
            project_name: "fixture ação \"name\"".into(),
            php_autoload: root.join("autoload.php"),
        };
        let fixture = Self {
            _temp: temp,
            root,
            settings,
        };
        fixture.install_tools(match family {
            Family::Go => &["scip-go"],
            Family::TypeScript => &["scip-typescript"],
            Family::Python => &["python3", "pip", "scip-python"],
            Family::Java => &["scip-java"],
            Family::Clang => &["cmake", "graphit-filter-clang-compdb", "scip-clang"],
            Family::Dotnet => &["dotnet", "scip-dotnet"],
            Family::Rust => &["rust-analyzer"],
            Family::Ruby => &["bundle", "ruby"],
            Family::Dart => &["dart"],
            Family::Php => &["php"],
        });
        fixture
    }
    fn install_tools(&self, tools: &[&str]) {
        // Copy in a child: a writable handle inherited by a parallel test's fork
        // would make executing the copy fail with ETXTBSY.
        assert!(
            Command::new(fake())
                .arg("--fixture-install")
                .arg(self.root.join("bin"))
                .args(tools)
                .status()
                .unwrap()
                .success()
        );
    }
    fn input(&self, name: &str, body: &str) {
        let path = self.settings.workspace.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    fn mode(&self, tool: &str, body: &str) {
        fs::write(self.root.join("bin").join(format!("{tool}.mode")), body).unwrap();
    }
    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(self.root.join("bin/calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    fn run(&self) -> Result<(), Error> {
        dispatch::run(&self.settings, &Control::default())
    }
}
fn args(call: &Value) -> Vec<&str> {
    call["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|argument| argument.as_str().unwrap())
        .collect()
}

#[test]
fn all_ten_journeys_execute_real_tools_with_isolated_paths() {
    for (family, tool, expected) in [
        (Family::Go, "scip-go", vec!["index", "--output"]),
        (
            Family::TypeScript,
            "scip-typescript",
            vec!["index", "--output"],
        ),
        (Family::Python, "scip-python", vec!["index", "--cwd"]),
        (Family::Java, "scip-java", vec!["index"]),
        (Family::Clang, "scip-clang", vec![]),
        (Family::Dotnet, "scip-dotnet", vec!["index", "--output"]),
        (Family::Rust, "rust-analyzer", vec!["scip", ".", "--output"]),
        (
            Family::Ruby,
            "bundle",
            vec!["exec", "scip-ruby", "--gem-metadata"],
        ),
        (
            Family::Dart,
            "dart",
            vec!["pub", "global", "run", "scip_dart", "--output"],
        ),
        (Family::Php, "php", vec!["-r"]),
    ] {
        let f = Fixture::new(family);
        f.input("tsconfig.json", "{}");
        f.input("compile_commands.json", "[]");
        f.input("composer.json", "{}");
        f.input("composer.lock", "{}");
        f.input("fixture.csproj", "");
        fs::write(&f.settings.output, "stale").unwrap();
        f.run().unwrap();
        let index =
            scip::types::Index::parse_from_bytes(&fs::read(&f.settings.output).unwrap()).unwrap();
        assert_eq!(index.documents[0].relative_path, "fixture.x");
        assert_eq!(index.documents[0].position_encoding.value(), 1);
        let calls = f.calls();
        let last = calls.last().unwrap();
        assert_eq!(last["tool"], tool);
        assert!(args(last).starts_with(&expected));
        for call in calls {
            assert_eq!(
                fs::canonicalize(call["cwd"].as_str().unwrap()).unwrap(),
                fs::canonicalize(&f.settings.workspace).unwrap()
            );
            assert!(
                call["env"]["PATH"]
                    .as_str()
                    .unwrap()
                    .contains(f.root.to_str().unwrap())
            );
        }
    }
}

#[test]
fn project_state_is_kept_apart_from_shared_download_caches() {
    let under = |value: &Value, root: &Path| Path::new(value.as_str().unwrap()).starts_with(root);
    for family in [
        Family::Python,
        Family::Java,
        Family::Clang,
        Family::Rust,
        Family::Ruby,
    ] {
        let f = Fixture::new(family);
        f.input("requirements.txt", "fixture");
        f.input("CMakeLists.txt", "");
        f.input("Gemfile", "");
        f.run().unwrap();
        let (cache, project) = (&f.settings.cache, &f.settings.project);
        let calls = f.calls();
        let last = calls.last().unwrap();
        let argument = |prefix: &str| {
            calls
                .iter()
                .flat_map(args)
                .find_map(|argument| argument.strip_prefix(prefix))
                .map(|path| Path::new(path).starts_with(project))
        };
        match family {
            Family::Python => {
                assert!(Path::new(args(&calls[0])[2]).starts_with(project));
                assert!(under(&last["env"]["PIP_CACHE_DIR"], cache));
            }
            Family::Java => {
                assert_eq!(argument("--targetroot="), Some(true));
                assert!(under(&last["env"]["GRADLE_USER_HOME"], cache));
            }
            Family::Clang => {
                assert!(Path::new(args(&calls[0])[3]).starts_with(project));
                assert_eq!(argument("--compdb-path="), Some(true));
            }
            Family::Rust => {
                assert!(under(&last["env"]["CARGO_TARGET_DIR"], project));
                assert!(under(&last["env"]["CARGO_HOME"], cache));
            }
            _ => {
                assert!(under(&last["env"]["BUNDLE_GEMFILE"], project));
                assert!(under(&last["env"]["BUNDLE_APP_CONFIG"], project));
                assert!(under(&last["env"]["BUNDLE_PATH"], cache));
            }
        }
        assert!(!cache.join("venv").exists() && !cache.join("scip-ruby.Gemfile").exists());
    }
}

#[test]
fn typescript_workspace_flags_or_inferred_configuration() {
    for (files, flag) in [
        (
            vec!["tsconfig.json", "pnpm-lock.yaml", "yarn.lock"],
            "--pnpm-workspaces",
        ),
        (vec!["tsconfig.json", "yarn.lock"], "--yarn-workspaces"),
        (vec!["tsconfig.json"], "--output"),
        (vec!["yarn.lock"], "--infer-tsconfig"),
    ] {
        let f = Fixture::new(Family::TypeScript);
        for file in files {
            f.input(file, "{}");
        }
        f.run().unwrap();
        let calls = f.calls();
        assert_eq!(args(&calls[0]).get(1).copied(), Some(flag));
        assert!(fs::read_dir(&f.settings.cache).unwrap().next().is_none());
    }
}

#[test]
fn python_version_precedence_venv_reuse_and_malformed_pyproject() {
    for (toml, version) in [
        (
            "[project]\nversion='2.3.4'\n[tool.poetry]\nversion='8.0.0'",
            "2.3.4",
        ),
        (
            "[project]\nversion=''\n[tool.poetry]\nversion='8.0.0'",
            "8.0.0",
        ),
        ("[project]\nname='fixture'", "0.0.0"),
    ] {
        let f = Fixture::new(Family::Python);
        f.input("pyproject.toml", toml);
        f.input("requirements.txt", "fixture");
        f.run().unwrap();
        let calls = f.calls();
        assert_eq!(calls[0]["tool"], "python3");
        assert_eq!(calls[1]["tool"], "pip");
        assert_eq!(
            args(calls.last().unwrap()).last().unwrap(),
            &format!("--project-version={version}")
        );
        f.run().unwrap();
        assert_eq!(
            f.calls()
                .iter()
                .filter(|call| call["tool"] == "python3")
                .count(),
            1
        );
    }
    for malformed in [
        "[project]\nversion=1",
        "[project",
        "[tool.poetry]\nversion=[]",
    ] {
        let f = Fixture::new(Family::Python);
        f.input("pyproject.toml", malformed);
        assert_eq!(f.run(), Err(Error::Input));
        assert!(f.calls().is_empty());
    }
}

#[test]
fn clang_priority_filter_and_dotnet_sorted_restore_failure() {
    for (files, compdb) in [
        (
            vec![
                "compile_commands.json",
                "build/compile_commands.json",
                "CMakeLists.txt",
            ],
            "compile_commands.json",
        ),
        (
            vec!["build/compile_commands.json", "CMakeLists.txt"],
            "build/compile_commands.json",
        ),
        (vec!["CMakeLists.txt"], "cmake-build/compile_commands.json"),
    ] {
        let f = Fixture::new(Family::Clang);
        for file in files {
            f.input(file, "[]");
        }
        f.run().unwrap();
        let calls = f.calls();
        let selected = args(calls.last().unwrap())[0]
            .strip_prefix("--compdb-path=")
            .unwrap();
        assert!(Path::new(selected).ends_with(compdb));
    }
    let mut f = Fixture::new(Family::Clang);
    f.input("compile_commands.json", "[]");
    f.settings.host_root = Some("C:\\ação".into());
    f.run().unwrap();
    let calls = f.calls();
    assert_eq!(calls[0]["tool"], "graphit-filter-clang-compdb");
    assert_eq!(calls[0]["env"]["GRAPHIT_SCIP_HOST_ROOT"], "C:\\ação");
    assert_eq!(Fixture::new(Family::Clang).run(), Err(Error::Input));
    let f = Fixture::new(Family::Dotnet);
    for file in [
        "z.sln",
        "a.sln",
        "x.slnx",
        "b.csproj",
        "a.vbproj",
        ".hidden.sln",
    ] {
        f.input(file, "");
    }
    fs::create_dir(f.settings.workspace.join("directory.csproj")).unwrap();
    f.run().unwrap();
    let calls = f.calls();
    let restored: Vec<_> = calls
        .iter()
        .filter(|call| args(call).first() == Some(&"restore"))
        .map(|call| {
            Path::new(args(call)[1])
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        })
        .collect();
    assert_eq!(
        restored,
        ["a.sln", "z.sln", "x.slnx", "b.csproj", "a.vbproj"]
    );
    let index = args(calls.last().unwrap());
    assert_eq!(index.len(), 9);
    assert!(index[4..].iter().all(|path| Path::new(path).is_absolute()));
    f.mode("dotnet", "exit=19");
    assert_eq!(f.run(), Err(Error::Child(19)));
    assert_eq!(f.calls().last().unwrap()["tool"], "dotnet");
    assert!(!f.settings.output.exists());
}

#[test]
fn dotnet_indexes_nested_projects_once_from_the_workspace_root() {
    let f = Fixture::new(Family::Dotnet);
    for file in [
        "tests/fixtures/vendor-dotnet/visualbasic/Corpus.vbproj",
        "tests/fixtures/vendor-dotnet/csharp/Corpus.csproj",
        "tests/fixtures/vendor-dotnet/visualbasic-constants/Corpus.vbproj",
        "tests/fixtures/vendor-dotnet/csharp-modern/Corpus.csproj",
    ] {
        f.input(file, "");
    }
    for excluded in [
        "bin/generated.csproj",
        "obj/generated.vbproj",
        "target/generated.csproj",
        "node_modules/generated.csproj",
        ".graphit/generated.csproj",
        "src/.hidden/generated.vbproj",
    ] {
        f.input(excluded, "");
    }
    f.run().unwrap();
    let calls = f.calls();
    assert_eq!(calls.len(), 5);
    let selected: Vec<_> = calls[..4].iter().map(|call| args(call)[1]).collect();
    let expected: Vec<_> = [
        "tests/fixtures/vendor-dotnet/csharp/Corpus.csproj",
        "tests/fixtures/vendor-dotnet/csharp-modern/Corpus.csproj",
        "tests/fixtures/vendor-dotnet/visualbasic/Corpus.vbproj",
        "tests/fixtures/vendor-dotnet/visualbasic-constants/Corpus.vbproj",
    ]
    .iter()
    .map(|path| f.settings.workspace.join(path))
    .collect();
    assert_eq!(
        selected,
        expected
            .iter()
            .map(|path| path.to_str().unwrap())
            .collect::<Vec<_>>()
    );
    assert_eq!(&args(calls.last().unwrap())[4..], selected);
    for call in calls {
        assert_eq!(
            fs::canonicalize(call["cwd"].as_str().unwrap()).unwrap(),
            fs::canonicalize(&f.settings.workspace).unwrap()
        );
        assert_eq!(
            call["env"]["DOTNET_CLI_HOME"],
            f.settings.cache.join("dotnet").to_str().unwrap()
        );
        assert_eq!(
            call["env"]["NUGET_PACKAGES"],
            f.settings.cache.join("nuget").to_str().unwrap()
        );
    }
}

#[test]
fn dotnet_uses_sdk_solution_membership_without_duplicate_project_inputs() {
    for extension in ["sln", "slnx"] {
        let f = Fixture::new(Family::Dotnet);
        f.input(&format!("solutions/Workspace.{extension}"), "SDK fixture");
        f.input("src/a ação/A.csproj", "");
        f.input("src/b/B.vbproj", "");
        f.input("standalone/C.csproj", "");
        f.mode(
            "dotnet",
            "projects=..\\src\\a ação\\A.csproj|../src/b/B.vbproj",
        );
        f.run().unwrap();
        let calls = f.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(args(&calls[0])[0], "sln");
        assert_eq!(args(&calls[0])[2], "list");
        let solution = f
            .settings
            .workspace
            .join(format!("solutions/Workspace.{extension}"));
        let standalone = f.settings.workspace.join("standalone/C.csproj");
        assert_eq!(
            args(&calls[1]),
            [
                "restore",
                solution.to_str().unwrap(),
                "/p:EnableWindowsTargeting=true"
            ]
        );
        assert_eq!(args(&calls[2])[1], standalone.to_str().unwrap());
        assert_eq!(
            &args(&calls[3])[4..],
            [solution.to_str().unwrap(), standalone.to_str().unwrap()]
        );
    }
}

#[test]
fn dotnet_rejects_empty_inputs_and_failed_solution_listing() {
    let f = Fixture::new(Family::Dotnet);
    assert_eq!(f.run(), Err(Error::Input));
    assert!(f.calls().is_empty());
    f.input("nested/Workspace.sln", "");
    f.mode("dotnet", "exit=23");
    assert_eq!(f.run(), Err(Error::Child(23)));
    assert_eq!(f.calls().len(), 1);
}

#[cfg(unix)]
#[test]
fn dotnet_discovery_does_not_follow_file_or_directory_links() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new(Family::Dotnet);
    let outside = f.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("Outside.csproj"), "").unwrap();
    symlink(&outside, f.settings.workspace.join("linked")).unwrap();
    symlink(
        outside.join("Outside.csproj"),
        f.settings.workspace.join("link.csproj"),
    )
    .unwrap();
    symlink(&f.settings.workspace, f.settings.workspace.join("loop")).unwrap();
    f.input("nested/Actual.vbproj", "");
    f.run().unwrap();
    let calls = f.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        args(&calls[0])[1],
        f.settings
            .workspace
            .join("nested/Actual.vbproj")
            .to_str()
            .unwrap()
    );
}

#[test]
fn ruby_nil_metadata_sorbet_and_dart_cache_php_inputs() {
    for sorbet in [false, true] {
        let f = Fixture::new(Family::Ruby);
        f.input("a.gemspec", "");
        f.input("Gemfile", "");
        if sorbet {
            f.input("sorbet/config", "");
        }
        f.mode("ruby", "metadata=null");
        f.run().unwrap();
        let calls = f.calls();
        let last = args(calls.last().unwrap());
        assert!(last.contains(&"fixture ação \"name\"@0.0.0"));
        assert_eq!(last.last() == Some(&"."), !sorbet);
        let gemfile = fs::read_to_string(f.settings.project.join("scip-ruby.Gemfile")).unwrap();
        assert!(gemfile.contains("ENV.fetch(\"GRAPHIT_SCIP_SOURCE_GEMFILE\")"));
        assert!(!gemfile.contains(f.root.to_str().unwrap()));
    }
    let f = Fixture::new(Family::Dart);
    f.run().unwrap();
    f.run().unwrap();
    assert_eq!(
        f.calls()
            .iter()
            .filter(|call| args(call).contains(&"activate"))
            .count(),
        1
    );
    let f = Fixture::new(Family::Php);
    assert_eq!(f.run(), Err(Error::Input));
    f.input("composer.json", "{}");
    assert_eq!(f.run(), Err(Error::Input));
    assert!(f.calls().is_empty());
}

#[test]
fn upstream_failure_missing_denied_empty_and_output_cleanup() {
    for (mode, error) in [
        ("exit=23", Error::Child(23)),
        ("output=missing", Error::Io),
        ("output=empty", Error::Io),
        ("output=malformed", Error::Input),
    ] {
        let f = Fixture::new(Family::Go);
        fs::write(&f.settings.output, "stale").unwrap();
        f.mode("scip-go", mode);
        assert_eq!(f.run(), Err(error));
    }
    let f = Fixture::new(Family::Go);
    fs::remove_file(
        f.root
            .join("bin")
            .join(format!("scip-go{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    assert_eq!(f.run(), Err(Error::MissingTool));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new(Family::Go);
        fs::set_permissions(
            f.root.join("bin/scip-go"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert_eq!(f.run(), Err(Error::DeniedTool));
    }
}

#[test]
fn whole_deadline_covers_multiple_commands() {
    let f = Fixture::new(Family::Dart);
    // Each command fits the budget, but both together exceed it. Leave enough
    // launch margin for parallel tests while retaining the 3s cleanup bound.
    f.mode("dart", "sleep=800");
    let control = Control::with_timeout(Some(Duration::from_millis(1300)));
    let start = Instant::now();
    assert_eq!(dispatch::run(&f.settings, &control), Err(Error::Deadline));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(f.calls().len(), 2);
}

#[test]
fn cancellation_interrupts_a_started_tool() {
    let f = Fixture::new(Family::Go);
    f.mode("scip-go", "hold=true");
    let control = Control::default();
    thread::scope(|scope| {
        let worker = scope.spawn(|| dispatch::run(&f.settings, &control));
        let ready = f.root.join("bin/hold-ready");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        control.cancelled.store(true, Ordering::Relaxed);
        assert_eq!(worker.join().unwrap(), Err(Error::Cancelled));
        assert!(ready.exists(), "fixture tool never started");
        let calls = f.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["tool"], "scip-go");
    });
    assert!(!f.settings.output.exists());
}

#[test]
fn concurrent_dispatches_keep_environment_isolated() {
    let first = Fixture::new(Family::Go);
    let second = Fixture::new(Family::Go);
    thread::scope(|scope| {
        let first = scope.spawn(|| first.run());
        let second = scope.spawn(|| second.run());
        first.join().unwrap().unwrap();
        second.join().unwrap().unwrap();
    });
    assert_ne!(
        first.calls()[0]["env"]["GOPATH"],
        second.calls()[0]["env"]["GOPATH"]
    );
}

#[cfg(unix)]
#[test]
fn captured_output_ends_when_the_leader_exits_with_a_descendant() {
    let f = Fixture::new(Family::Ruby);
    f.input("a.gemspec", "");
    let pid = f.root.join("descendant.pid");
    f.mode("ruby", &format!("descendant={}", pid.display()));
    let start = Instant::now();
    f.run().unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    let pid: i32 = fs::read_to_string(pid).unwrap().parse().unwrap();
    // A terminated orphan can remain a zombie until its parent init reaps it.
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
        assert_eq!(
            stat.split(')').nth(1).unwrap().trim().chars().next(),
            Some('Z')
        );
    }
    #[cfg(target_os = "macos")]
    {
        let state = Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "stat="])
            .output()
            .unwrap();
        assert!(
            state.status.success() || (state.status.code() == Some(1) && state.stderr.is_empty()),
            "could not inspect descendant {pid}: {state:?}"
        );
        let state = String::from_utf8(state.stdout).unwrap();
        assert!(
            state.trim().is_empty() || state.trim().starts_with('Z'),
            "descendant {pid} is still running: {state}"
        );
    }
}

#[test]
fn scip_run_rejects_invalid_configuration() {
    for (family, timeout) in [("unknown", "1000"), ("go", "0"), ("go", "soon")] {
        let output = Command::new(env!("CARGO_BIN_EXE_scip-run"))
            .env("GRAPHIT_SCIP_FAMILY", family)
            .env("GRAPHIT_SCIP_TIMEOUT_MS", timeout)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stderr, b"invalid SCIP configuration\n");
    }
}

// Production images provide these Linux runtime paths; orchestration remains
// covered by the portable subprocess fixtures on Windows and macOS.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "native adapter qualification requires installed Linux Ruby/Bundler and PHP"]
fn real_ruby_gemspec_and_php_vendor_api_receive_literal_paths() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new(Family::Ruby);
    fs::remove_file(f.root.join("bin/ruby")).unwrap();
    symlink("/usr/bin/ruby", f.root.join("bin/ruby")).unwrap();
    f.input(
        "a.gemspec",
        "Gem::Specification.new { |s| s.name='actual-ruby'; s.version='4.5.6' }",
    );
    f.input("Gemfile", "");
    f.run().unwrap();
    let calls = f.calls();
    assert!(args(calls.last().unwrap()).contains(&"actual-ruby@4.5.6"));
    f.input("Gemfile", "raise 'wrong literal source path' unless __dir__ == ENV.fetch('GRAPHIT_SCIP_EXPECTED_WORKSPACE')\n");
    assert!(
        Command::new("/usr/bin/ruby")
            .args([
                "-rbundler",
                "-e",
                "Bundler::Dsl.evaluate(ARGV.fetch(0), nil, {})"
            ])
            .arg(f.settings.project.join("scip-ruby.Gemfile"))
            .env(
                "GRAPHIT_SCIP_SOURCE_GEMFILE",
                f.settings.workspace.join("Gemfile")
            )
            .env("GRAPHIT_SCIP_EXPECTED_WORKSPACE", &f.settings.workspace)
            .status()
            .unwrap()
            .success()
    );
    let f = Fixture::new(Family::Php);
    fs::remove_file(f.root.join("bin/php")).unwrap();
    symlink("/usr/bin/php", f.root.join("bin/php")).unwrap();
    f.input("composer.json", "{}");
    f.input("composer.lock", "{}");
    fs::write(&f.settings.php_autoload,r#"<?php namespace ScipPhp; class Indexer { public function __construct($root,$version,$options) { if ($root !== getcwd() || $version !== '0.0.1' || $options !== []) { exit(90); } } public function index() { return new class { public function serializeToString() { return "\x0a\x13\x1a\x11file:///workspace\x12\x0d\x0a\x09fixture.x\x30\x01"; } }; } }"#).unwrap();
    f.run().unwrap();
    let index =
        scip::types::Index::parse_from_bytes(&fs::read(&f.settings.output).unwrap()).unwrap();
    assert_eq!(index.documents[0].relative_path, "fixture.x");
}

#[cfg(windows)]
#[test]
fn completed_windows_jobs_do_not_consume_cleanup_notifications_while_polling() {
    let f = Fixture::new(Family::Go);
    // Ensure the leader is polled repeatedly before its ordinary successful exit.
    f.mode("scip-go", "sleep=80");
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        let result = (0..3).try_for_each(|_| f.run());
        let _ = sender.send(result);
    });
    // A regression in JobObject completion consumption blocks cleanup even
    // though the leader exited. Keep that regression bounded in this test.
    assert_eq!(
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("completed job blocked waiting for an already consumed notification"),
        Ok(())
    );
    worker.join().unwrap();
}

/// The local invocation: the installed entrypoint, run as the current user with a cleared
/// environment, copies the source into the workspace and runs the dispatcher beside it,
/// with the image environment from its record.
#[cfg(unix)]
#[test]
fn local_entrypoint_copies_the_source_and_restores_the_image_environment() {
    let f = Fixture::new(Family::Go);
    let source = f.root.join("source");
    fs::create_dir_all(source.join(".git")).unwrap();
    fs::write(source.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(source.join("go.mod"), "module example.com/x\n").unwrap();
    fs::write(source.join("x.go"), "package x\n").unwrap();
    // Install the two executables under their image names, as an image does.
    let install = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let bin = install.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::hard_link(
        env!("CARGO_BIN_EXE_scip-entrypoint"),
        bin.join("graphit-scip-index"),
    )
    .unwrap();
    fs::hard_link(env!("CARGO_BIN_EXE_scip-run"), bin.join("graphit-scip-run")).unwrap();
    let record = install.path().join("share/graphit-scip/environment.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(
        &record,
        serde_json::to_vec(&serde_json::json!({
            "PATH": f.root.join("bin"),
            "GRAPHIT_SCIP_FAMILY": "go",
            "GOTOOLCHAIN": "local",
        }))
        .unwrap(),
    )
    .unwrap();
    let local = |extra: &[(&str, &str)]| {
        Command::new(bin.join("graphit-scip-index"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GRAPHIT_SCIP_WORKSPACE", "copy")
            .env("GRAPHIT_SCIP_SOURCE_DIR", &source)
            .env("GRAPHIT_SCIP_WORKSPACE_DIR", &f.settings.workspace)
            .env("GRAPHIT_SCIP_CACHE_DIR", &f.settings.cache)
            .env("GRAPHIT_SCIP_PROJECT_DIR", &f.settings.project)
            .env("GRAPHIT_SCIP_OUTPUT_DIR", f.root.join("output"))
            .env("GRAPHIT_SCIP_TIMEOUT_MS", "60000")
            .envs(extra.iter().copied())
            .output()
            .unwrap()
    };
    let run = local(&[]);
    assert!(run.status.success(), "{run:?}");
    let index =
        scip::types::Index::parse_from_bytes(&fs::read(&f.settings.output).unwrap()).unwrap();
    assert_eq!(index.documents[0].relative_path, "fixture.x");
    let calls = f.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["tool"], "scip-go");
    assert_eq!(
        fs::canonicalize(calls[0]["cwd"].as_str().unwrap()).unwrap(),
        fs::canonicalize(&f.settings.workspace).unwrap()
    );
    assert_eq!(
        Path::new(calls[0]["env"]["GOPATH"].as_str().unwrap()),
        f.settings.cache.join("go")
    );
    // The record's PATH comes first, then the caller's.
    let path = calls[0]["env"]["PATH"].as_str().unwrap();
    assert!(
        path.starts_with(f.root.join("bin").to_str().unwrap()),
        "{path}"
    );
    assert!(path.ends_with(":/usr/bin:/bin"), "{path}");
    assert_eq!(
        fs::read_to_string(f.settings.workspace.join("x.go")).unwrap(),
        "package x\n"
    );
    assert!(!f.settings.workspace.join(".git").exists());
    assert!(f.settings.cache.join("home").is_dir());
    // A second run needs an empty workspace: the caller owns a fresh copy per run.
    let reused = local(&[]);
    assert_eq!(reused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&reused.stderr).contains("empty directory"));
    fs::remove_dir_all(&f.settings.workspace).unwrap();
    // A failing indexer's code comes back to the caller, without an index.
    f.mode("scip-go", "exit=23");
    let failed = local(&[]);
    assert_eq!(failed.status.code(), Some(23));
    assert!(!f.settings.output.exists());
    fs::remove_dir_all(&f.settings.workspace).unwrap();
    for (key, value, message) in [
        ("GRAPHIT_SCIP_OUTPUT_DIR", "relative", "absolute"),
        ("GRAPHIT_SCIP_WORKSPACE", "overlay", "copy"),
        ("GRAPHIT_SCIP_OVERLAY", "1", "exclude"),
    ] {
        let rejected = local(&[(key, value)]);
        assert_eq!(rejected.status.code(), Some(1), "{key}");
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains(message),
            "{key}: {rejected:?}"
        );
    }
}
