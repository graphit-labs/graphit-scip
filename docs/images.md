# Building, testing and releasing the images

Each `images/<family>/Dockerfile` builds the Rust tools from this crate in a
`graphit-tools` stage, installs the upstream indexer on the language's official
base image, sets `GRAPHIT_SCIP_FAMILY` and uses `graphit-scip-index` as the
entrypoint, and records the image environment for local runs
([local.md](local.md)). Build from the repository root:

```sh
docker build -t graphit-scip-go:dev -f images/go/Dockerfile .
```

## The .NET indexer

The `dotnet` image builds scip-dotnet from source with two patches:

- `vendor/scip-dotnet/fix-symbol-origins.patch`, on scip-dotnet commit
  `3e1f671`: correct symbol origins (namespaces, source versus metadata, generic
  arity, escaping), C# 14 `field` references, explicit UTF-16 position encoding,
  and the use of the rebuilt Roslyn task below. It packs as
  `0.2.14-graphit.2` for net10.0.
- `vendor/roslyn-msbuild/fix-command-line-transport.patch`, on Roslyn commit
  `35d9211`: the MSBuild task passes each original compiler argument through
  item metadata so escaped arguments (for example Visual Basic defines) reach
  the workspace intact.

Both upstream archives are pinned by SHA-256 in the Dockerfile. To change a
patch, apply it to the pinned archive, edit, and regenerate it with `diff -ruN`;
`patch --fuzz=0` must still apply it. The scip-dotnet protobuf bindings in the
patch were regenerated with `protoc 3.21.12 --csharp_out=ScipDotnet scip.proto`
from SCIP v0.10.0. License and notice files for both projects are installed
under `/opt/vendor-licenses`.

## Tests

| Command | What it does | Needs |
| --- | --- | --- |
| `cargo run --locked --offline --target host-tuple --bin xtask -- check` | fmt, clippy and the test suite (the dispatcher runs against a compiled fake indexer) | Rust only |
| `cargo run --locked --bin xtask -- docker-smoke` | builds the clang image and checks host-database translation through the overlay (the read-only source stays unchanged), entrypoint errors, exit codes, deadline and SIGTERM | Docker |
| `cargo run --locked --bin xtask -- images-smoke [family [image]]` | builds each other image (or uses `image`), indexes a small project twice from a read-only `/source` with the overlay, a shared `/cache` and a per-project `/cache/project`, checks that project state stays out of `/cache`, then indexes it once more as a local run (unprivileged, `env -i`, `GRAPHIT_SCIP_WORKSPACE=copy` with every directory given by variable), and checks each result with `scip print` and `scip lint`; `.NET` also runs the C#/VB corpus in `tests/fixtures/vendor-dotnet` | Docker, `scip` CLI, network for dependencies |
| `cargo test --test dispatch -- --ignored` | runs the Ruby and PHP API calls against the real interpreters | Linux with Ruby/Bundler and PHP |

## Releasing

Push a `vMAJOR.MINOR.PATCH` tag. The release workflow runs the checks and the
clang image smoke test, then `release-metadata` turns the tag and the
`images/*/Dockerfile` directories into the build matrix and tags (see the
README); each image is built and pushed to GHCR. To preview:

```sh
RELEASE_TAG=v0.2.1 cargo run --locked --bin release-metadata
```
