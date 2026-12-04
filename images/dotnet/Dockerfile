FROM rust:1.98.0-slim-bookworm AS graphit-tools
WORKDIR /tools
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --locked --release --bin scip-entrypoint --bin scip-run --bin filter-clang-compdb \
    && install -D target/release/scip-entrypoint /out/graphit-scip-index \
    && install -D target/release/scip-run /out/graphit-scip-run \
    && install -D target/release/filter-clang-compdb /out/graphit-filter-clang-compdb

# Roslyn's MSBuild task and BuildHost with the argument-transport patch (vendor/roslyn-msbuild).
FROM mcr.microsoft.com/dotnet/sdk:10.0.401-noble@sha256:e70cdb7f80b0348f5cb85f19a8f670fca061f033d57eed12fa003d58b0e06317 AS roslyn-vendor
ENV NUGET_PACKAGES=/nuget
ARG ROSLYN_PROPS="-p:TargetFrameworks=net10.0 -p:NetCurrent=net10.0 -p:NetRoslynBuildHostNetCoreVersion=net10.0 -p:DotNetBuildSourceOnly=true -p:DotNetBuildTests=false -p:DotNetUseShippingVersions=true"
ARG TASK=src/Compilers/Core/MSBuildTask/MSBuild/Microsoft.Build.Tasks.CodeAnalysis.csproj
ARG HOST=src/Workspaces/MSBuild/BuildHost/Microsoft.CodeAnalysis.Workspaces.MSBuild.BuildHost.csproj
WORKDIR /roslyn-source
RUN apt-get update && apt-get install -y --no-install-recommends curl patch ca-certificates && rm -rf /var/lib/apt/lists/*
COPY vendor/roslyn-msbuild /roslyn-correction
RUN curl -fsSL https://codeload.github.com/dotnet/roslyn/tar.gz/35d9211b841e7613c1d2f8f5af6d628ace696c4c -o /tmp/roslyn.tar.gz \
    && echo 'a479b751c9809aece5cdb7eec0bcc6eb1f75b4e927af29dd86c30287c2e6201c  /tmp/roslyn.tar.gz' | sha256sum -c - \
    && tar -xzf /tmp/roslyn.tar.gz --strip-components=1 -C /roslyn-source \
    && rm /tmp/roslyn.tar.gz \
    && patch --batch --fuzz=0 -p1 -i /roslyn-correction/fix-command-line-transport.patch
RUN dotnet restore $TASK -p:Configuration=Release $ROSLYN_PROPS \
    && dotnet restore $HOST -p:Configuration=Release $ROSLYN_PROPS \
    && dotnet build $TASK -c Release -m:1 $ROSLYN_PROPS \
    && dotnet build $HOST -c Release -m:1 $ROSLYN_PROPS

# scip-dotnet with the symbol-origin patch (vendor/scip-dotnet), packed as a local tool.
FROM mcr.microsoft.com/dotnet/sdk:10.0.401-noble@sha256:e70cdb7f80b0348f5cb85f19a8f670fca061f033d57eed12fa003d58b0e06317 AS dotnet-vendor
WORKDIR /vendor-source
RUN apt-get update && apt-get install -y --no-install-recommends curl patch ca-certificates && rm -rf /var/lib/apt/lists/*
COPY vendor/scip-dotnet /vendor-correction
COPY --from=roslyn-vendor /roslyn-source/artifacts/bin/Microsoft.Build.Tasks.CodeAnalysis/Release/net10.0 /vendor-source/GraphitRoslyn/Tasks
COPY --from=roslyn-vendor /roslyn-source/artifacts/bin/Microsoft.CodeAnalysis.Workspaces.MSBuild.BuildHost/Release/net10.0 /vendor-source/GraphitRoslyn/Host
COPY vendor/roslyn-msbuild/LICENSE /vendor-source/GraphitRoslyn.LICENSE
COPY vendor/roslyn-msbuild/NOTICE /vendor-source/GraphitRoslyn.NOTICE
RUN curl -fsSL https://codeload.github.com/sourcegraph/scip-dotnet/tar.gz/3e1f671e65692f517b0d35521fd1951c63939e3c -o /tmp/upstream.tar.gz \
    && echo '6ec527899eecb016ad1b7b3f69d87de6c4d7b31b3ea5202d6b9169e276eb912d  /tmp/upstream.tar.gz' | sha256sum -c - \
    && tar -xzf /tmp/upstream.tar.gz --strip-components=1 -C /vendor-source \
    && rm /tmp/upstream.tar.gz \
    && patch --batch --fuzz=0 -p1 -i /vendor-correction/fix-symbol-origins.patch \
    && cp /vendor-correction/NOTICE /vendor-source/NOTICE \
    && dotnet pack ScipDotnet/ScipDotnet.csproj -c Release -p:TargetFrameworks=net10.0 -p:PackageVersion=0.2.14-graphit.2 -p:GraphitRoslynStage=/vendor-source/GraphitRoslyn -o /vendorfeed

FROM mcr.microsoft.com/dotnet/sdk:10.0.401-noble@sha256:e70cdb7f80b0348f5cb85f19a8f670fca061f033d57eed12fa003d58b0e06317
RUN apt-get update && apt-get install -y --no-install-recommends util-linux ca-certificates git curl && rm -rf /var/lib/apt/lists/*
COPY --from=dotnet-vendor /vendorfeed /vendorfeed
COPY vendor/scip-dotnet/NuGet.Config /vendorfeed/NuGet.Config
RUN dotnet tool install scip-dotnet --configfile /vendorfeed/NuGet.Config --framework net10.0 --version 0.2.14-graphit.2 --tool-path /opt/scip-dotnet --no-cache \
    && rm -rf /vendorfeed
COPY vendor/roslyn-msbuild/LICENSE vendor/roslyn-msbuild/NOTICE /opt/vendor-licenses/roslyn/
COPY vendor/scip-dotnet/LICENSE vendor/scip-dotnet/NOTICE /opt/vendor-licenses/scip-dotnet/
ENV PATH="/opt/scip-dotnet:${PATH}" GRAPHIT_SCIP_FAMILY=dotnet
COPY --from=graphit-tools /out/ /usr/local/bin/
# The image environment, for local runs that start without it (docs/local.md).
RUN ["/usr/local/bin/graphit-scip-index", "--record-environment"]
ENTRYPOINT ["/usr/local/bin/graphit-scip-index"]
