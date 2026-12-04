FROM rust:1.98.0-slim-bookworm AS graphit-tools
WORKDIR /tools
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --locked --release --bin scip-entrypoint --bin scip-run --bin filter-clang-compdb \
    && install -D target/release/scip-entrypoint /out/graphit-scip-index \
    && install -D target/release/scip-run /out/graphit-scip-run \
    && install -D target/release/filter-clang-compdb /out/graphit-filter-clang-compdb

FROM golang:1.26.6-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends util-linux ca-certificates git && rm -rf /var/lib/apt/lists/*
RUN go install github.com/scip-code/scip-go/cmd/scip-go@v0.2.7 && cp /go/bin/scip-go /usr/local/bin/scip-go
ENV GRAPHIT_SCIP_FAMILY=go
COPY --from=graphit-tools /out/ /usr/local/bin/
# The image environment, for local runs that start without it (docs/local.md).
RUN ["/usr/local/bin/graphit-scip-index", "--record-environment"]
ENTRYPOINT ["/usr/local/bin/graphit-scip-index"]
