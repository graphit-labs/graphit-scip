FROM rust:1.98.0-slim-bookworm AS graphit-tools
WORKDIR /tools
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --locked --release --bin scip-entrypoint --bin scip-run --bin filter-clang-compdb \
    && install -D target/release/scip-entrypoint /out/graphit-scip-index \
    && install -D target/release/scip-run /out/graphit-scip-run \
    && install -D target/release/filter-clang-compdb /out/graphit-filter-clang-compdb

FROM node:24-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends util-linux ca-certificates curl git python3 python3-pip python3-venv && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://registry.npmjs.org/@sourcegraph/scip-python/-/scip-python-0.6.6.tgz -o /tmp/scip-python.tgz \
    && echo 'aa828bd51820834a399dec0015b08500a952d008d6c46e4c03e982dbc06d8313afd0384ee3374bf2eef5e75171129a43a57315be6efec974a35e8b68547f5c31  /tmp/scip-python.tgz' | sha512sum -c - \
    && npm install -g /tmp/scip-python.tgz \
    && rm /tmp/scip-python.tgz
ENV GRAPHIT_SCIP_FAMILY=python
COPY --from=graphit-tools /out/ /usr/local/bin/
# The image environment, for local runs that start without it (docs/local.md).
RUN ["/usr/local/bin/graphit-scip-index", "--record-environment"]
ENTRYPOINT ["/usr/local/bin/graphit-scip-index"]
