# Graphit SCIP images

Docker images that index a project with the maintained upstream
[SCIP](https://github.com/scip-code/scip) indexer for its language. Graphit Code
runs them to get compiler-accurate symbols; when an image is missing or fails,
Graphit falls back to its syntax parsers.

Images are published as `ghcr.io/graphit-labs/graphit-scip-<family>`:

| Family | Languages | Indexer | The project needs |
| --- | --- | --- | --- |
| `go` | Go | scip-go 0.2.7 | `go.mod` |
| `typescript` | TypeScript, JavaScript | scip-typescript 0.4.0 | `package.json`; `tsconfig.json` recommended |
| `python` | Python | scip-python 0.6.6 | optional `requirements.txt` / `pyproject.toml` |
| `java` | Java, Kotlin | scip-java 0.13.1 | a Maven or Gradle build |
| `clang` | C, C++ | scip-clang 0.4.0 | `compile_commands.json`, `build/compile_commands.json` or `CMakeLists.txt` |
| `dotnet` | C#, Visual Basic | scip-dotnet 0.2.14-graphit.2 | a solution or project file |
| `rust` | Rust | rust-analyzer | a Cargo project |
| `ruby` | Ruby | scip-ruby 0.4.8 | optional Gemfile, gemspec, Sorbet config |
| `dart` | Dart | scip_dart 1.6.2 | `pubspec.yaml` and `dart pub get` output |
| `php` | PHP | scip-php `71a5b11` | `composer.json`, `composer.lock` and `vendor/` |

`clang` and `ruby` are linux/amd64 only (their indexers ship x86_64 binaries);
the rest are also published for linux/arm64. Tags: `MAJOR.MINOR.PATCH`,
`MAJOR.MINOR`, `MAJOR`, `latest`, and `v1`, the tag Graphit Code uses by default.

## Running an image

The caller passes the project and gets back `index.scip`. The project is
read-only to the image: every write (build output, dependency installs,
generated configuration) lands in a writable layer on top of it. Download
caches that make the next run faster live in `/cache`, and the project's own
build state (a venv, a build directory, a target directory) lives in
`/cache/project`.

| Mount / variable | Meaning |
| --- | --- |
| `/source` (read-only) + `/overlay` (empty, e.g. tmpfs) with `GRAPHIT_SCIP_OVERLAY=1` | The entrypoint mounts an OverlayFS of `/source` at `/workspace`; writes go to `/overlay` and never reach the project. Mounting needs root in the container plus `--cap-add=SYS_ADMIN --security-opt=apparmor=unconfined`. |
| `/source` (read-only) + `/workspace` (empty, writable, e.g. tmpfs) with `GRAPHIT_SCIP_WORKSPACE=copy` | The entrypoint copies `/source` (without its top-level `.git`) into `/workspace`. Needs no privilege: run as any user, with `--cap-drop=ALL --security-opt=no-new-privileges --read-only --network=none` and tmpfs `/workspace`, `/cache` and `/tmp`. Build state then lives in `/cache/project` for the run only. |
| `/workspace` | Alternatively, a writable layer the caller prepared over the project (for example its own overlay), never the project itself. |
| `/cache` | Persistent download caches (modules, packages, registries), safe to share between projects of one family; `HOME`, `TMPDIR` and the XDG dirs live here too. |
| `/cache/project` | Optional, persistent, one per project (and version): that project's build state, so reindexing is incremental. Without it, the state goes to `/overlay/project` and is discarded with the container. |
| `/output` | Receives `index.scip`. |
| `GRAPHIT_SCIP_UID`, `GRAPHIT_SCIP_GID` | Numeric user the indexer runs as (the entrypoint, as root, switches to it). Without them and `GRAPHIT_SCIP_OWNER`, the indexer runs as the container's own user (`--user`). |
| `GRAPHIT_SCIP_OWNER=output-mount` | Instead of UID/GID: run as the owner of `/output` (used for Windows hosts). |
| `GRAPHIT_SCIP_TIMEOUT_MS` | Optional deadline for the whole run. |
| `GRAPHIT_SCIP_HOST_ROOT` | Clang only: the project's path as the host sees it, so absolute host paths in `compile_commands.json` are translated to `/workspace`. Other families ignore it. |
| `GRAPHIT_SCIP_PROJECT_NAME` | Package name for scip-python, and for scip-ruby without a gemspec (default `workspace`). |

```sh
docker run --rm --cap-add=SYS_ADMIN --security-opt=apparmor=unconfined \
  --mount "type=bind,src=$PWD,dst=/source,readonly" --tmpfs /overlay \
  --mount "type=bind,src=$HOME/.cache/scip-go,dst=/cache" \
  --mount "type=bind,src=$PWD/.scip-state,dst=/cache/project" \
  --mount "type=bind,src=$PWD/.scip,dst=/output" \
  -e GRAPHIT_SCIP_OVERLAY=1 -e GRAPHIT_SCIP_UID="$(id -u)" -e GRAPHIT_SCIP_GID="$(id -g)" \
  ghcr.io/graphit-labs/graphit-scip-go:v1
```

Graphit's indexing workers run repository code this way, in gVisor or a rootless Docker
daemon:

```sh
docker run --rm --network=none --cap-drop=ALL --security-opt=no-new-privileges --read-only \
  --user 65534:65534 --memory=4g --memory-swap=4g --cpus=2 --pids-limit=1024 \
  --mount "type=bind,src=$PWD,dst=/source,readonly" --mount "type=bind,src=$PWD/.scip,dst=/output" \
  --tmpfs /workspace:rw,exec,nosuid,nodev,size=4g,mode=1777 \
  --tmpfs /cache:rw,exec,nosuid,nodev,size=4g,mode=1777 --tmpfs /tmp:rw,size=256m,mode=1777 \
  -e GRAPHIT_SCIP_WORKSPACE=copy ghcr.io/graphit-labs/graphit-scip-go:v1
```

Exit codes: `0` success with a nonempty index; `1` I/O failure or missing/empty
output; `2` invalid configuration or missing project input; `124` deadline;
`130` cancelled (SIGINT/SIGTERM/SIGHUP); `126`/`127` indexer not executable/not
found; any other code is the upstream indexer's (`128 + signal` for signals).

## Binaries

The images are built from this crate:

- `scip-entrypoint` (installed as `graphit-scip-index`, the image entrypoint):
  mounts the overlay, prepares `/cache`, the project state and `/output`, then drops privileges with
  `setpriv` and execs `/usr/local/bin/graphit-scip-run`. A custom image can reuse
  it with its own `graphit-scip-run`.
- `scip-run` (`graphit-scip-run`): runs the indexer for `GRAPHIT_SCIP_FAMILY`
  (set by each image) and fills in the index's position encoding. See
  [docs/indexing.md](docs/indexing.md).
- `filter-clang-compdb` (`graphit-filter-clang-compdb`): translates a host
  compilation database for scip-clang.
- `release-metadata` and `xtask`: release and development tooling, see
  [docs/images.md](docs/images.md).

## Development

```sh
cargo run --locked --offline --target host-tuple --bin xtask -- check   # fmt, clippy, tests
cargo run --locked --bin xtask -- docker-smoke      # build and exercise the clang image
cargo run --locked --bin xtask -- images-smoke go   # build and index a sample project
```

The tests need no Docker: they run the dispatcher against a fake indexer.
