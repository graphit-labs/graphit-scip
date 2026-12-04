# Running the entrypoint without Docker

The image entrypoint, `/usr/local/bin/graphit-scip-index`, also runs as a plain
executable: inside a container started without mounts, privileges or Docker
(an ECS Fargate task, a CI job), or in any environment that holds the family's
toolchain. Graphit Code runs it this way as a family's **local command**
(`ast.scip.<family>.command`), so indexing workers without Docker still get
SCIP. Graphit's Docker runs (read-only `/source` with an overlay) are
unchanged.

## Invocation contract

The caller runs the entrypoint with no arguments, as any user, and passes
everything through the environment:

| Variable | Meaning |
| --- | --- |
| `GRAPHIT_SCIP_WORKSPACE=copy` | Prepare the workspace by copying the source into it. Needs no privilege. Excludes `GRAPHIT_SCIP_OVERLAY`. |
| `GRAPHIT_SCIP_SOURCE_DIR` | The project. Read, never written. The top-level `.git` is not copied, nor any of the directories below that lie inside it. |
| `GRAPHIT_SCIP_WORKSPACE_DIR` | An existing, **empty** directory the caller owns and removes afterwards. The indexer runs in it and may write anything there (build output, an inferred `tsconfig.json`). |
| `GRAPHIT_SCIP_CACHE_DIR` | Download caches for the family, kept between runs and safe to share between projects. `HOME`, `TMPDIR` and the XDG directories are placed in it. |
| `GRAPHIT_SCIP_PROJECT_DIR` | This project (and version)'s build state: venv, CMake build, target directory, Gemfile. Kept between runs for incremental indexing. Defaults to `<cache>/project`. |
| `GRAPHIT_SCIP_OUTPUT_DIR` | Receives `index.scip`. |
| `GRAPHIT_SCIP_FAMILY` | The family (`go`, `typescript`, …). Optional inside a SCIP image, which records its own. |
| `GRAPHIT_SCIP_TIMEOUT_MS` | Optional deadline for the whole run. |
| `GRAPHIT_SCIP_HOST_ROOT` | Clang only: the path the project's `compile_commands.json` uses for it (the source directory); those paths are translated to the workspace. |
| `GRAPHIT_SCIP_PROJECT_NAME` | As in the container. |

Every `*_DIR` must be an absolute path. Without them the entrypoint uses the
container mounts (`/source`, `/workspace`, `/cache`, `/cache/project` or
`/overlay/project`, `/output`), which is how Docker runs keep working.
Without `GRAPHIT_SCIP_UID`/`GID`/`OWNER` the indexer runs as the current user:
no `setpriv`, no `chown`, no mount.

The exit codes are the container's: `0` with a nonempty, encoding-normalized
`<output>/index.scip`, `1` for I/O failures (including a workspace that is not
empty), `2` for configuration, `124` deadline, `130` cancelled (SIGTERM/SIGINT;
the indexer's whole process group is stopped), `126`/`127` indexer not
executable/missing, otherwise the indexer's own code. The caller keeps its own
deadline and output checks; Graphit Code treats any failure as "no SCIP" and
uses its native parsers.

Graphit Code sets exactly this: a fresh `workspace-*` directory and the output
directory beside the family's caches under its installation
(`cache/scip/<family>/`), the per-project directory it also mounts at
`/cache/project` for Docker runs, and the time left of the indexing request. It
keeps its own environment otherwise (minus any `GRAPHIT_SCIP_*`).

## The image environment

A caller such as a Graphit job daemon starts the entrypoint with a minimal
environment, without the image's `ENV` (the toolchain's `PATH`, `JAVA_HOME`,
`GOTOOLCHAIN`, …). Each image therefore records its environment when it is
built:

```dockerfile
RUN ["/usr/local/bin/graphit-scip-index", "--record-environment"]
```

which writes `/usr/local/share/graphit-scip/environment.json` (relative to the
executable: `<bin>/../share/graphit-scip/environment.json`). On every run the
entrypoint adds it under its caller's environment: the recorded `PATH`
directories come first, then the caller's, and every other recorded variable
applies only where the caller has none. Without the file the caller's
environment is used as it is.

## A worker image with Graphit

Start from the family's image and add a Graphit Linux release (built on glibc
2.35, so it runs on the images' Debian bookworm):

```dockerfile
FROM ghcr.io/graphit-labs/graphit-scip-typescript:v1
RUN apt-get update && apt-get install -y --no-install-recommends openssh-client \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home graphit \
    && install -d -m 0700 -o graphit -g graphit /home/graphit/.graphit
# The extracted Linux release archive (graphit next to graphit-runtime/) and the Graphit
# image's entrypoint (scripts/graphit-entrypoint.sh in graphit-code)
COPY graphit-linux-amd64/ /usr/local/bin/
COPY --chmod=0755 graphit-entrypoint.sh /usr/local/bin/graphit-entrypoint
ENV HOME=/home/graphit GRAPHIT_GLOBAL_DIR=/home/graphit/.graphit GRAPHIT_DAEMON__MODE=worker \
    GRAPHIT_AST__SCIP__TYPESCRIPT__COMMAND=/usr/local/bin/graphit-scip-index
USER graphit
ENTRYPOINT ["/usr/local/bin/graphit-entrypoint"]
```

Or the inverse: start from an image with Graphit and copy the toolchain in at
the same paths, together with the recorded environment and the two
executables:

```dockerfile
FROM ghcr.io/graphit-labs/graphit-code:latest
COPY --from=ghcr.io/graphit-labs/graphit-scip-go:v1 /usr/local/go /usr/local/go
COPY --from=ghcr.io/graphit-labs/graphit-scip-go:v1 /usr/local/bin/scip-go \
  /usr/local/bin/graphit-scip-index /usr/local/bin/graphit-scip-run /usr/local/bin/
COPY --from=ghcr.io/graphit-labs/graphit-scip-go:v1 /usr/local/share/graphit-scip/ \
  /usr/local/share/graphit-scip/
ENV GRAPHIT_AST__SCIP__GO__COMMAND=/usr/local/bin/graphit-scip-index
```

Run either with no added capability (`docker run` without `--cap-add`, or a
Fargate task). Graphit Code's indexing-workers guide covers the worker side.

## Running it by hand

```sh
mkdir -p /tmp/scip/workspace /tmp/scip/output
docker run --rm --user "$(id -u):$(id -g)" --cap-drop=ALL --security-opt=no-new-privileges \
  --mount "type=bind,src=$PWD,dst=/src,readonly" --mount "type=bind,src=/tmp/scip,dst=/state" \
  --entrypoint /usr/bin/env ghcr.io/graphit-labs/graphit-scip-go:v1 -i PATH=/usr/bin:/bin \
  GRAPHIT_SCIP_WORKSPACE=copy GRAPHIT_SCIP_SOURCE_DIR=/src \
  GRAPHIT_SCIP_WORKSPACE_DIR=/state/workspace GRAPHIT_SCIP_CACHE_DIR=/state/cache \
  GRAPHIT_SCIP_PROJECT_DIR=/state/project GRAPHIT_SCIP_OUTPUT_DIR=/state/output \
  /usr/local/bin/graphit-scip-index
```

`env -i` shows that nothing from the image's `ENV` is needed: the record
supplies it. `images-smoke` runs every image this way after its overlay runs.
