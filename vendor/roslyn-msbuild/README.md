# Roslyn MSBuild argument transport

`fix-command-line-transport.patch` applies to
[dotnet/roslyn `35d9211`](https://github.com/dotnet/roslyn/tree/35d9211b841e7613c1d2f8f5af6d628ace696c4c).
`images/dotnet/Dockerfile` builds the patched MSBuild task and BuildHost, which
ship inside the scip-dotnet package. See
[docs/images.md](../../docs/images.md#the-net-indexer).
