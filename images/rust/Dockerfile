FROM rust:1.98.0-slim-bookworm AS graphit-tools
WORKDIR /tools
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --locked --release --bin scip-entrypoint --bin scip-run --bin filter-clang-compdb \
    && install -D target/release/scip-entrypoint /out/graphit-scip-index \
    && install -D target/release/scip-run /out/graphit-scip-run \
    && install -D target/release/filter-clang-compdb /out/graphit-filter-clang-compdb

FROM rust:1-bookworm
RUN rustup component add rust-analyzer rust-src
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libopenblas-pthread-dev libgfortran-12-dev && rm -rf /var/lib/apt/lists/*
ENV GRAPHIT_SCIP_FAMILY=rust
COPY --from=graphit-tools /out/ /usr/local/bin/
# The image environment, for local runs that start without it (docs/local.md).
RUN ["/usr/local/bin/graphit-scip-index", "--record-environment"]
ENTRYPOINT ["/usr/local/bin/graphit-scip-index"]
