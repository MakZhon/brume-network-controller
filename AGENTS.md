# AGENTS.md — Brume Network Controller (Rust)

## Purpose and context

This repository develops a small, safe OpenWrt control plane for GL.iNet Brume 3 (GL-MT5000), currently in Russia. The owner develops locally via WSL Ubuntu and **cannot physically recover the router** during these milestones. A working `nfqws2` setup already exists on the production router (`NFQUEUE 200`, `/etc/init.d/zapret-youtube`, `/etc/firewall.user`).

Read `README.md`, `docs/ARCHITECTURE.md`, `docs/ROADMAP.md`, and `docs/REFERENCES.md` before proposing edits. The project is currently **M0 + M1 only**.

## Absolutely non-negotiable

1. **Never SSH/SCP into, probe, install on, restart, or change configuration/firewall on production Brume.** Not even read-only collection until the owner authorizes that exact operation. Do not ask for router passwords.
2. Do not access any production device or LAN host remotely; no router IPs as test targets. Use only `127.0.0.1` and deterministic fixtures during M0/M1.
3. Do not write, execute or suggest automatic commands that modify the user's primary Windows/WSL network interfaces or system firewall. `linux-lab` tests must use an explicitly isolated namespace or VM with safety guards, in a later milestone.
4. Existing `nfqws2`, queue 200, init script, and firewall rules are externally managed; they must never be taken over or duplicated automatically.
5. No write APIs, engine actions, strategy switching, auto-updates, proxy setup, or rollback mutations in M0/M1. No genetic-search experiments.
6. Use **Rust** for backend: Tokio, Axum, Serde, tracing, thiserror/anyhow (as appropriate). Use Svelte + TypeScript + Vite for UI. No Go backend, Tauri, JVM, or Docker runtime on router.
7. Do not shell-interpolate external strings. All system process calls (later) must use structured `Command` arguments with timeouts, whitelist, bounded output and mockable runners. In current default `mock` mode no system commands execute.
8. Treat results as observations, not proof: NFQUEUE counters do not imply successful YouTube video; router `OUTPUT` probes do not verify a LAN client's `FORWARD` path. Missing measurements become `unknown`, never fabricated success.
9. Redact secrets and personal information. No passwords, proxy secrets, authorization headers, video tokens or unredacted packets in Git/logs.
10. All code must have tests and clear error handling. Explicitly document any unverifiable assumptions about GL.iNet firmware, kernel, procd, libc, iptables.

## Milestone M0 + M1: implement now

- Rust backend `controller/` with Axum HTTP API on loopback only.
- DTOs and domain models separating observed status, freshness, source and uncertainty.
- `PlatformInspector`, `EngineInspector` and `CommandRunner` abstractions for later OpenWrt adapters. In M1, production adapter is a **stub** or parser-only implementation; it must NOT execute commands against production.
- Deterministic fixtures for running/stopped `nfqws2`, no NFQUEUE, missing commands, malformed responses, unsupported firewall variants.
- Read-only endpoints: `GET /api/v1/status`, `GET /api/v1/engines`, `GET /api/v1/firewall`, `GET /api/v1/system`, and `GET /healthz`.
- Svelte read-only dashboard using real local mock API, with refresh state, errors and explicitly marked mock values.
- Unit/integration tests: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`; `npm run build` in `web/`.
- Small Makefile and documentation for WSL local execution and future cross-compile target (`aarch64-unknown-linux-musl`), but **do not deploy**.

## Architecture and learning

- No premature microservices or databases. Keep Rust backend in one crate first with clear modules and traits.
- Prefer simple, explicit ownership and error types. Use Tokio concurrency only when justified; use cancellation and bounded tasks.
- Web API and UI never call arbitrary shell commands. Every future management action needs a typed operation contract and authorization.
- Add brief educational notes on key Rust choices (`Result`, `Arc`, async tasks and trait boundaries), plus rationale for any dependencies.
- Ask before expanding scope beyond M0/M1; do not silently implement M2–M6.

## Definition of done for current milestone

A mock demo runs entirely locally in WSL, tests and frontend build pass, README contains reproducible commands, and a network/firewall diff on host and production is **zero**. No binaries installed on Brume, and the dashboard never mislabels mock telemetry as real.
