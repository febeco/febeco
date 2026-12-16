# Febeco Browser

Ultra-lightweight Rust native browser runtime, CDP engine, MCP server, and Windows installer (`FebecoSetup-x64.exe`).

> Docs: [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md) · [`docs/BRAND_AND_DESIGN.md`](docs/BRAND_AND_DESIGN.md)

## Phase 1 (P0) Architecture
- `crates/febeco-contracts`: Shared protocol types, `BrowserBackend` trait, and error types.
- `crates/febeco-launcher`: Lightweight Chrome/Chromium launcher (bloat-free flags + optional session inheritance).
- `crates/febeco-engine`: Direct Rust CDP engine (`snapshot`/`act`/`diff`/`run`, tracker blocking, isolated agent tabs).
- `crates/febeco-mcp`: Native Rust MCP server (`stdio` / `HTTP`) + `skills/febeco/SKILL.md`.
- `crates/febeco-daemon`: Single-binary CLI (`febeco.exe`) integrating launcher, engine, and MCP server.
