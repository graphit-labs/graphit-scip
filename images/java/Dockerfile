FROM rust:1.98.0-slim-bookworm AS graphit-tools
WORKDIR /tools
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --locked --release --bin scip-entrypoint --bin scip-run --bin filter-clang-compdb \
    && install -D target/release/scip-entrypoint /out/graphit-scip-index \
    && install -D target/release/scip-run /out/graphit-scip-run \
    && install -D target/release/filter-clang-compdb /out/graphit-filter-clang-compdb

FROM eclipse-temurin:25-jdk-noble
RUN apt-get update && apt-get install -y --no-install-recommends util-linux ca-certificates curl maven git && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://github.com/scip-code/scip-java/releases/download/v0.13.1/scip-java-v0.13.1 -o /usr/local/bin/scip-java && chmod +x /usr/local/bin/scip-java
ENV GRAPHIT_SCIP_FAMILY=java
COPY --from=graphit-tools /out/ /usr/local/bin/
# The image environment, for local runs that start without it (docs/local.md).
RUN ["/usr/local/bin/graphit-scip-index", "--record-environment"]
ENTRYPOINT ["/usr/local/bin/graphit-scip-index"]
