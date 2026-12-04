//! Runs the maintained upstream SCIP indexer for one language family.
mod encoding;
mod process;

use serde::Deserialize;
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fmt, fs,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const RUBY_METADATA: &str = "require 'json'; s=Gem::Specification.load(ARGV.fetch(0)); print JSON.generate(s ? {name:s.name,version:s.version.to_s} : nil)";
const PHP_INDEX: &str = "require $argv[1]; $indexer = new \\ScipPhp\\Indexer($argv[2], \"0.0.1\", []); if (file_put_contents($argv[3], $indexer->index()->serializeToString()) === false) { exit(1); }";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Family {
    Go,
    TypeScript,
    Python,
    Java,
    Clang,
    Dotnet,
    Rust,
    Ruby,
    Dart,
    Php,
}
impl Family {
    pub fn parse(value: &str) -> Result<Self, Error> {
        Ok(match value {
            "go" => Self::Go,
            "typescript" => Self::TypeScript,
            "python" => Self::Python,
            "java" => Self::Java,
            "clang" => Self::Clang,
            "dotnet" => Self::Dotnet,
            "rust" => Self::Rust,
            "ruby" => Self::Ruby,
            "dart" => Self::Dart,
            "php" => Self::Php,
            _ => return Err(Error::Config),
        })
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Error {
    Config,
    Input,
    Io,
    MissingTool,
    DeniedTool,
    Child(i32),
    Cancelled,
    Deadline,
}
impl Error {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Config | Self::Input => 2,
            Self::Io => 1,
            Self::MissingTool => 127,
            Self::DeniedTool => 126,
            Self::Child(code) => code,
            Self::Cancelled => 130,
            Self::Deadline => 124,
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Config => "invalid SCIP configuration",
            Self::Input => "required SCIP input is missing or invalid",
            Self::Io => "SCIP execution or output failed",
            Self::MissingTool => "required SCIP executable is missing",
            Self::DeniedTool => "SCIP executable permission denied",
            Self::Child(_) => "upstream SCIP command failed",
            Self::Cancelled => "SCIP execution cancelled",
            Self::Deadline => "SCIP execution deadline exceeded",
        })
    }
}
impl std::error::Error for Error {}

/// Cancellation flag and optional deadline for one whole dispatch.
#[derive(Clone, Default)]
pub struct Control {
    pub cancelled: Arc<AtomicBool>,
    pub deadline: Option<Instant>,
}
impl Control {
    pub fn with_timeout(timeout: Option<Duration>) -> Self {
        Self {
            deadline: timeout.and_then(|timeout| Instant::now().checked_add(timeout)),
            ..Self::default()
        }
    }
    pub fn check(&self) -> Result<(), Error> {
        if self.cancelled.load(Ordering::Relaxed) {
            Err(Error::Cancelled)
        } else if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            Err(Error::Deadline)
        } else {
            Ok(())
        }
    }
}

/// Where a run reads and writes. Each directory comes from its `GRAPHIT_SCIP_*_DIR`
/// variable, as an absolute path, and defaults to the container's mount point.
pub struct Layout {
    /// The project, never written: `GRAPHIT_SCIP_SOURCE_DIR`, default `/source`.
    pub source: PathBuf,
    /// The writable tree the indexer runs in: `GRAPHIT_SCIP_WORKSPACE_DIR`, default `/workspace`.
    pub workspace: PathBuf,
    /// Download caches shared across projects: `GRAPHIT_SCIP_CACHE_DIR`, default `/cache`.
    pub cache: PathBuf,
    /// This project's build state: `GRAPHIT_SCIP_PROJECT_DIR`, default `<cache>/project` when
    /// that directory exists (or `copy` prepares the workspace), else `/overlay/project`.
    pub project: PathBuf,
    /// Receives `index.scip`: `GRAPHIT_SCIP_OUTPUT_DIR`, default `/output`.
    pub output: PathBuf,
}
impl Layout {
    /// `copy`: the workspace is a copy of the source, with no overlay to keep build state.
    pub fn from_env(copy: bool) -> Result<Self, Error> {
        let directory = |name: &str, default: &str| -> Result<PathBuf, Error> {
            match std::env::var_os(name) {
                None => Ok(default.into()),
                Some(value) => {
                    let path = PathBuf::from(value);
                    if path.is_absolute() {
                        Ok(path)
                    } else {
                        Err(Error::Config)
                    }
                }
            }
        };
        let cache = directory("GRAPHIT_SCIP_CACHE_DIR", "/cache")?;
        let shared = cache.join("project");
        let project = match std::env::var_os("GRAPHIT_SCIP_PROJECT_DIR") {
            Some(_) => directory("GRAPHIT_SCIP_PROJECT_DIR", "")?,
            None if copy || shared.is_dir() => shared,
            None => "/overlay/project".into(),
        };
        Ok(Self {
            source: directory("GRAPHIT_SCIP_SOURCE_DIR", "/source")?,
            workspace: directory("GRAPHIT_SCIP_WORKSPACE_DIR", "/workspace")?,
            cache,
            project,
            output: directory("GRAPHIT_SCIP_OUTPUT_DIR", "/output")?,
        })
    }
}

/// One dispatch's inputs. Children get this PATH and environment; the process environment is untouched.
/// `cache` holds download caches shared by every project; `project` holds this project's own state.
pub struct Settings {
    pub family: Family,
    pub workspace: PathBuf,
    pub cache: PathBuf,
    pub project: PathBuf,
    pub output: PathBuf,
    pub path: OsString,
    pub host_root: Option<OsString>,
    pub project_name: String,
    pub php_autoload: PathBuf,
}
impl Settings {
    /// The layout from the environment (see [`Layout`]), with the family from
    /// `GRAPHIT_SCIP_FAMILY`.
    pub fn from_env() -> Result<Self, Error> {
        let family = std::env::var("GRAPHIT_SCIP_FAMILY").map_err(|_| Error::Config)?;
        let layout = Layout::from_env(false)?;
        Ok(Self {
            family: Family::parse(&family)?,
            workspace: layout.workspace,
            cache: layout.cache,
            project: layout.project,
            output: layout.output.join("index.scip"),
            path: std::env::var_os("PATH").unwrap_or_default(),
            host_root: std::env::var_os("GRAPHIT_SCIP_HOST_ROOT").filter(|root| !root.is_empty()),
            project_name: std::env::var("GRAPHIT_SCIP_PROJECT_NAME")
                .ok()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "workspace".into()),
            php_autoload: "/opt/scip-php/vendor/autoload.php".into(),
        })
    }
}

fn flag(prefix: &str, path: &Path) -> OsString {
    let mut value = OsString::from(prefix);
    value.push(path);
    value
}

/// Project files below the workspace, sorted by extension priority, then path.
/// Hidden and generated directories are skipped and links are not followed.
fn dotnet_projects(workspace: &Path) -> Result<Vec<PathBuf>, Error> {
    const EXTENSIONS: [&str; 4] = ["sln", "slnx", "csproj", "vbproj"];
    let mut found = Vec::new();
    let walk = walkdir::WalkDir::new(workspace)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_str().unwrap_or("");
            entry.depth() == 0
                || !(name.starts_with('.')
                    || entry.file_type().is_dir()
                        && ["bin", "obj", "node_modules", "target"].contains(&name))
        });
    for entry in walk {
        let entry = entry.map_err(|_| Error::Io)?;
        let rank = entry.path().extension().and_then(|extension| {
            EXTENSIONS
                .iter()
                .position(|wanted| extension == OsStr::new(wanted))
        });
        if let Some(rank) = rank.filter(|_| entry.file_type().is_file()) {
            found.push((rank, entry.into_path()));
        }
    }
    found.sort();
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

/// Lexically resolve `.` and `..` without touching the filesystem.
fn lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
}

#[derive(Default, Deserialize)]
struct Pyproject {
    #[serde(default)]
    project: Versioned,
    #[serde(default)]
    tool: PythonTool,
}
#[derive(Default, Deserialize)]
struct PythonTool {
    #[serde(default)]
    poetry: Versioned,
}
#[derive(Default, Deserialize)]
struct Versioned {
    version: Option<String>,
}

/// `[project].version`, then `[tool.poetry].version`, then `0.0.0`.
fn python_version(workspace: &Path) -> Result<String, Error> {
    let text = match fs::read_to_string(workspace.join("pyproject.toml")) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err(Error::Input),
    };
    let project: Pyproject = toml::from_str(&text).map_err(|_| Error::Input)?;
    Ok([project.project.version, project.tool.poetry.version]
        .into_iter()
        .flatten()
        .find(|version| !version.is_empty())
        .unwrap_or_else(|| "0.0.0".into()))
}

struct Runner<'a> {
    settings: &'a Settings,
    control: &'a Control,
    environment: Vec<(&'static str, OsString)>,
}
impl Runner<'_> {
    fn env(&mut self, key: &'static str, value: impl Into<OsString>) {
        self.environment.push((key, value.into()));
    }
    fn cache_env(&mut self, key: &'static str, relative: &str) {
        self.env(key, self.settings.cache.join(relative));
    }
    fn command(&self, tool: &str) -> Command {
        let mut command = Command::new(tool);
        command
            .current_dir(&self.settings.workspace)
            .env("PATH", &self.settings.path)
            .envs(self.environment.iter().map(|(key, value)| (key, value)));
        command
    }
    fn run(&self, command: Command) -> Result<(), Error> {
        process::execute(command, self.control, false).map(drop)
    }
    fn capture(&self, command: Command) -> Result<Vec<u8>, Error> {
        process::execute(command, self.control, true)
    }
}

/// Run the family's indexer. Success requires a nonempty, valid index at `settings.output`.
pub fn run(settings: &Settings, control: &Control) -> Result<(), Error> {
    control.check()?;
    match fs::remove_file(&settings.output) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(Error::Io),
        _ => {}
    }
    let workspace = &settings.workspace;
    let output = &settings.output;
    let mut runner = Runner {
        settings,
        control,
        environment: Vec::new(),
    };
    match settings.family {
        Family::Go => {
            runner.cache_env("GOPATH", "go");
            runner.cache_env("GOCACHE", "go-build");
            let mut command = runner.command("scip-go");
            command.args(["index", "--output"]).arg(output);
            runner.run(command)?;
        }
        Family::TypeScript => {
            runner.cache_env("npm_config_cache", "npm");
            runner.cache_env("COREPACK_HOME", "corepack");
            let mut command = runner.command("scip-typescript");
            command.arg("index");
            if workspace.join("tsconfig.json").is_file() {
                if workspace.join("pnpm-lock.yaml").is_file() {
                    command.arg("--pnpm-workspaces");
                } else if workspace.join("yarn.lock").is_file() {
                    command.arg("--yarn-workspaces");
                }
            } else {
                // scip-typescript writes the inferred tsconfig.json into the workspace.
                command.arg("--infer-tsconfig");
            }
            command.arg("--output").arg(output);
            runner.run(command)?;
        }
        Family::Python => {
            let version = python_version(workspace)?;
            runner.cache_env("npm_config_cache", "npm");
            runner.cache_env("PIP_CACHE_DIR", "pip");
            let venv = settings.project.join("venv");
            let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
            if !bin
                .join(if cfg!(windows) {
                    "python.exe"
                } else {
                    "python3"
                })
                .is_file()
            {
                let mut command = runner.command("python3");
                command.args(["-m", "venv"]).arg(&venv);
                runner.run(command)?;
            }
            let path = std::env::join_paths(
                std::iter::once(bin).chain(std::env::split_paths(&settings.path)),
            )
            .map_err(|_| Error::Config)?;
            runner.env("PATH", path);
            if workspace.join("requirements.txt").is_file() {
                let mut command = runner.command("pip");
                command.args(["install", "-r", "requirements.txt"]);
                runner.run(command)?;
            }
            let mut command = runner.command("scip-python");
            command
                .args(["index", "--cwd"])
                .arg(workspace)
                .arg("--output")
                .arg(output)
                .arg(format!("--project-name={}", settings.project_name))
                .arg(format!("--project-version={version}"));
            runner.run(command)?;
        }
        Family::Java => {
            runner.env(
                "MAVEN_OPTS",
                flag("-Dmaven.repo.local=", &settings.cache.join("maven")),
            );
            runner.cache_env("GRADLE_USER_HOME", "gradle");
            // SemanticDB output is rebuilt on every run; clear it so deleted sources leave no symbols.
            let target = settings.project.join("java-target");
            match fs::remove_dir_all(&target) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Error::Io);
                }
                _ => {}
            }
            let mut command = runner.command("scip-java");
            command
                .arg("index")
                .arg(flag("--output=", output))
                .arg(flag("--targetroot=", &target));
            runner.run(command)?;
        }
        Family::Clang => {
            let compdb = if workspace.join("compile_commands.json").is_file() {
                PathBuf::from("compile_commands.json")
            } else if workspace.join("build/compile_commands.json").is_file() {
                PathBuf::from("build/compile_commands.json")
            } else if workspace.join("CMakeLists.txt").is_file() {
                let mut command = runner.command("cmake");
                command
                    .args(["-S", ".", "-B"])
                    .arg(settings.project.join("cmake-build"))
                    .arg("-DCMAKE_EXPORT_COMPILE_COMMANDS=ON");
                runner.run(command)?;
                settings.project.join("cmake-build/compile_commands.json")
            } else {
                return Err(Error::Input);
            };
            let compdb = if let Some(root) = &settings.host_root {
                runner.env("GRAPHIT_SCIP_HOST_ROOT", root);
                runner.env("GRAPHIT_SCIP_WORKSPACE_DIR", workspace);
                let translated = settings.project.join("graphit-compile-commands.json");
                let mut command = runner.command("graphit-filter-clang-compdb");
                command.arg(&compdb).arg(&translated);
                runner.run(command)?;
                translated
            } else {
                compdb
            };
            let mut command = runner.command("scip-clang");
            command
                .arg(flag("--compdb-path=", &compdb))
                .arg(flag("--index-output-path=", output));
            runner.run(command)?;
        }
        Family::Dotnet => {
            let projects = dotnet_projects(workspace)?;
            if projects.is_empty() {
                return Err(Error::Input);
            }
            runner.cache_env("DOTNET_CLI_HOME", "dotnet");
            runner.cache_env("NUGET_PACKAGES", "nuget");
            // Solutions cover their member projects; let the SDK read both solution formats.
            let mut members = HashSet::new();
            for solution in projects
                .iter()
                .filter(|path| path.extension().is_some_and(|e| e == "sln" || e == "slnx"))
            {
                let mut command = runner.command("dotnet");
                command.arg("sln").arg(solution).arg("list");
                let listing =
                    String::from_utf8(runner.capture(command)?).map_err(|_| Error::Input)?;
                let directory = solution.parent().ok_or(Error::Input)?;
                members.extend(
                    listing
                        .lines()
                        .map(|line| PathBuf::from(line.replace('\\', "/")))
                        .filter(|path| {
                            path.extension()
                                .is_some_and(|e| e == "csproj" || e == "vbproj")
                        })
                        .map(|path| lexical(&directory.join(path))),
                );
            }
            let inputs: Vec<_> = projects
                .into_iter()
                .filter(|path| !members.contains(path))
                .collect();
            for project in &inputs {
                let mut command = runner.command("dotnet");
                command
                    .arg("restore")
                    .arg(project)
                    .arg("/p:EnableWindowsTargeting=true");
                runner.run(command)?;
            }
            let mut command = runner.command("scip-dotnet");
            command
                .args(["index", "--output"])
                .arg(output)
                .arg("--skip-dotnet-restore")
                .args(inputs);
            runner.run(command)?;
        }
        Family::Rust => {
            runner.cache_env("CARGO_HOME", "cargo");
            runner.env("CARGO_TARGET_DIR", settings.project.join("target"));
            runner.env("RUSTUP_HOME", "/usr/local/rustup");
            let mut command = runner.command("rust-analyzer");
            command.args(["scip", ".", "--output"]).arg(output);
            runner.run(command)?;
        }
        Family::Ruby => {
            runner.cache_env("BUNDLE_PATH", "bundle");
            runner.env("BUNDLE_APP_CONFIG", settings.project.join("bundle-config"));
            // A project-state Gemfile, with its lock beside it, adds scip-ruby to the project's own bundle.
            let gemfile = settings.project.join("scip-ruby.Gemfile");
            runner.env("BUNDLE_GEMFILE", &gemfile);
            let mut body = String::from("source \"https://rubygems.org\"\n");
            let source = workspace.join("Gemfile");
            if source.is_file() {
                runner.env("GRAPHIT_SCIP_SOURCE_GEMFILE", source);
                body.push_str("eval_gemfile ENV.fetch(\"GRAPHIT_SCIP_SOURCE_GEMFILE\")\n");
            }
            body.push_str("gem \"scip-ruby\", \"0.4.8\"\n");
            fs::write(&gemfile, body).map_err(|_| Error::Io)?;
            let mut command = runner.command("bundle");
            command.arg("install");
            runner.run(command)?;
            let mut gemspecs: Vec<_> = fs::read_dir(workspace)
                .map_err(|_| Error::Io)?
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(|path| path.extension().is_some_and(|e| e == "gemspec") && path.is_file())
                .collect();
            gemspecs.sort();
            #[derive(Deserialize)]
            struct Gem {
                name: String,
                version: String,
            }
            let gem: Option<Gem> = match gemspecs.first() {
                Some(gemspec) => {
                    let mut command = runner.command("ruby");
                    command.args(["-e", RUBY_METADATA]).arg(gemspec);
                    serde_json::from_slice(&runner.capture(command)?).map_err(|_| Error::Input)?
                }
                None => None,
            };
            let metadata = gem.map_or_else(
                || format!("{}@0.0.0", settings.project_name),
                |gem| format!("{}@{}", gem.name, gem.version),
            );
            let mut command = runner.command("bundle");
            command
                .args(["exec", "scip-ruby", "--gem-metadata"])
                .arg(metadata)
                .arg("--index-file")
                .arg(output);
            if !workspace.join("sorbet/config").is_file() {
                command.arg(".");
            }
            runner.run(command)?;
        }
        Family::Dart => {
            runner.cache_env("PUB_CACHE", "pub");
            if !settings
                .cache
                .join("pub/global_packages/scip_dart")
                .is_dir()
            {
                let mut command = runner.command("dart");
                command.args(["pub", "global", "activate", "scip_dart", "1.6.2"]);
                runner.run(command)?;
            }
            let mut command = runner.command("dart");
            command
                .args(["pub", "global", "run", "scip_dart", "--output"])
                .arg(output)
                .arg("./");
            runner.run(command)?;
        }
        Family::Php => {
            if !workspace.join("composer.json").is_file()
                || !workspace.join("composer.lock").is_file()
            {
                return Err(Error::Input);
            }
            runner.cache_env("COMPOSER_HOME", "composer");
            runner.cache_env("COMPOSER_CACHE_DIR", "composer-cache");
            let mut command = runner.command("php");
            command
                .args(["-r", PHP_INDEX, "--"])
                .arg(&settings.php_autoload)
                .arg(workspace)
                .arg(output);
            runner.run(command)?;
        }
    }
    if !fs::metadata(output).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0) {
        return Err(Error::Io);
    }
    encoding::normalize(output, settings.family, control)
}
