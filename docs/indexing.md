# How each image indexes a project

`graphit-scip-run` runs inside the image, in `/workspace`, as the unprivileged
user. It removes any old `/output/index.scip`, runs the steps below for
`GRAPHIT_SCIP_FAMILY`, checks that the indexer wrote a nonempty index, and
fills in the index's position encoding.

The paths below are the container's; a local run gives each directory by
variable instead ([local.md](local.md)) and copies the source into its
workspace rather than overlaying it.

The project itself is mounted read-only at `/source`; `/workspace` is an
overlay on top of it, so whatever an indexer or build tool writes into the
project (build directories, lockfiles, an inferred `tsconfig.json`) stays in
the overlay and is discarded with the container. Everything else goes to
`/cache`, `/cache/project` or `/output`:

- `/cache` holds download caches (modules, packages, registries). Their
  entries are keyed by name and version, so one `/cache` per family is shared
  by every project.
- `/cache/project` holds one project's build state: the Python venv, the
  CMake build directory, the Ruby Gemfile and its lock, Java's SemanticDB
  output and Rust's target directory. Mount one per project (and version) so
  state never leaks between projects; Graphit Code keys it like that. Without
  the mount, the state goes to `/overlay/project` and is discarded with the
  container.

Both persist, so a second run reuses them and is much faster. The overlay's
upper layer is never kept: copied-up files would shadow later source changes.
The .NET `obj/` directories stay in the overlay: MSBuild can only move them
per project file, and one shared path would mix the projects of a solution.

The whole run shares one deadline (`GRAPHIT_SCIP_TIMEOUT_MS`). Each tool runs in
its own process group (a Job Object on Windows); on deadline, cancellation or
exit, the whole group is killed, so no build server or language server outlives
the run.

| Family | Steps | `/cache` | `/cache/project` |
| --- | --- | --- | --- |
| Go | `scip-go index` | `go`, `go-build` | |
| TypeScript | With `tsconfig.json`: `scip-typescript index`, adding `--pnpm-workspaces` or `--yarn-workspaces` when the lockfile is present. Without one: `scip-typescript index --infer-tsconfig`, which writes its inferred `tsconfig.json` into the overlay. | `npm`, `corepack` | |
| Python | Create a venv once, `pip install -r requirements.txt` when present, then `scip-python index`. The version comes from `[project]` or `[tool.poetry]` in `pyproject.toml`, else `0.0.0`. | `pip`, `npm` | `venv` |
| Java | `scip-java index` (Maven or Gradle) | `maven`, `gradle` | `java-target` |
| Clang | Use `compile_commands.json`, else `build/compile_commands.json`, else configure CMake into `/cache/project/cmake-build`. With `GRAPHIT_SCIP_HOST_ROOT`, translate the database first (below). Then `scip-clang`. | | `cmake-build`, `graphit-compile-commands.json` |
| .NET | Find `.sln`, `.slnx`, `.csproj` and `.vbproj` files (skipping hidden, `bin`, `obj`, `node_modules` and `target` directories). Projects listed by a solution are reached through it. Restore each input, then one `scip-dotnet index` over all of them. | `dotnet`, `nuget` | |
| Rust | `rust-analyzer scip .` | `cargo` | `target` |
| Ruby | A project-state Gemfile adds scip-ruby 0.4.8 to the project's own Gemfile; `bundle install`; gem name and version come from the first gemspec. Then `bundle exec scip-ruby` (on the whole directory unless `sorbet/config` exists). | `bundle` | `scip-ruby.Gemfile` and its lock, `bundle-config` |
| Dart | Activate scip_dart 1.6.2 once, then run it. | `pub` | |
| PHP | Requires `composer.json` and `composer.lock`; runs the scip-php indexer API directly. | `composer`, `composer-cache` | |

## Position encoding

SCIP ranges count characters in a unit given by `Document.position_encoding`.
Several indexers leave it unspecified, so the dispatcher fills it in from what
each pinned indexer actually emits. Coordinates are never converted and an
explicit encoding is kept as is.

| Indexer | Unspecified encoding means |
| --- | --- |
| scip-go, scip-clang, scip-php, scip-ruby | UTF-8 code units |
| scip-typescript, scip-python, scip-java, scip-dotnet, scip_dart | UTF-16 code units |
| rust-analyzer | not assumed (it states its encoding; an unspecified one is rejected) |

scip-ruby's UTF-8 columns were confirmed against the 0.4.8 x86_64-linux gem with
non-ASCII text before a definition and a reference;
`tests/fixtures/dispatch/ruby-unicode.scip` keeps that output as a test. The
rewrite streams one message at a time, so large indexes are not held in memory.
Unknown top-level index fields are dropped.

## Clang compilation databases from the host

A `compile_commands.json` generated on the host holds host paths, which never
match the container's (on Windows hosts they cannot). With
`GRAPHIT_SCIP_HOST_ROOT` set to the project's host path, the dispatcher runs
`graphit-filter-clang-compdb`, which writes `/cache/project/graphit-compile-commands.json`
with paths under the root rewritten to `/workspace`, in `directory`, `file`,
`arguments` and `command`. Paths outside the root are left as they are. POSIX,
drive-letter and UNC roots are supported; Windows roots match
case-insensitively and accept either separator. Only the clang image reads
this variable.

```sh
GRAPHIT_SCIP_HOST_ROOT=/home/me/project \
  filter-clang-compdb compile_commands.json out.json
```
