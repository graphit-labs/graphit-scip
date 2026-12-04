FROM rust:1.98.0-slim-bookworm AS graphit-tools
WORKDIR /tools
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --locked --release --bin scip-entrypoint --bin scip-run --bin filter-clang-compdb \
    && install -D target/release/scip-entrypoint /out/graphit-scip-index \
    && install -D target/release/scip-run /out/graphit-scip-run \
    && install -D target/release/filter-clang-compdb /out/graphit-filter-clang-compdb

FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends util-linux ca-certificates curl git build-essential clang cmake ninja-build libtinfo6 && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://github.com/sourcegraph/scip-clang/releases/download/v0.4.0/scip-clang-x86_64-linux -o /usr/local/bin/scip-clang && chmod +x /usr/local/bin/scip-clang
ENV GRAPHIT_SCIP_FAMILY=clang
COPY --from=graphit-tools /out/ /usr/local/bin/
# The image environment, for local runs that start without it (docs/local.md).
RUN ["/usr/local/bin/graphit-scip-index", "--record-environment"]
ENTRYPOINT ["/usr/local/bin/graphit-scip-index"]
