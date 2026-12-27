# AGENTS.md — Brume Network Controller (Rust)

## Purpose and context

This repository develops a small, safe OpenWrt control plane for GL.iNet Brume 3 (GL-MT5000), currently in Russia. The owner develops locally via WSL Ubuntu and **cannot physically recover the router** during these milestones. A working `nfqws2` setup already exists on the production router (`NFQUEUE 200`, `/etc/init.d/zapret-youtube`, `/etc/firewall.user`).

Read `README.md`, `docs/ARCHITECTURE.md`, `docs/ROADMAP.md`, and `docs/REFERENCES.md` before proposing edits. Use `docs/ROADMAP.md` as the source of milestone scope, status and acceptance criteria. Follow `docs/ARCHITECTURE.md` for component boundaries and safety invariants. Before designing a feature, study the relevant projects and reuse limits in `docs/REFERENCES.md`.

Distinguish **implemented** behavior (check the code and supported modes), **verified** behavior (state the evidence and environment) and **planned** work (requires an owner assignment). Track local checks, independent review, owner acceptance and hardware validation separately.

## Absolutely non-negotiable

1. **Never SSH/SCP into, probe, install on, restart, or change configuration/firewall on production Brume.** Not even read-only collection until the owner authorizes that exact operation. Do not ask for router passwords.
2. Do not access any production device or LAN host remotely; no router IPs as test targets. Keep the API on loopback. Use only `127.0.0.1` and deterministic fixtures for routine checks. Any other test environment requires explicit owner approval.
3. Do not write, execute or suggest automatic commands that modify the user's primary Windows/WSL network interfaces or system firewall. `linux-lab` tests must use an explicitly isolated namespace or VM with safety guards, in a later milestone.
4. Existing `nfqws2`, queue 200, init script, and firewall rules are externally managed; they must never be taken over or duplicated automatically.
5. Preserve read-only modes. Keep existing draft edits and pointer changes confined to the authenticated local stand. Do not add write APIs, engine actions, strategy switching, auto-updates, proxy setup or rollback mutations without explicit owner authorization and the applicable safety checks. No genetic-search experiments.
6. Use **Rust** for backend: Tokio, Axum, Serde, tracing, thiserror/anyhow (as appropriate). Use Svelte + TypeScript + Vite for UI. No Go backend, Tauri, JVM, or Docker runtime on router.
7. Do not shell-interpolate external strings. All system process calls must use structured `Command` arguments with timeouts, whitelist, bounded output and mockable runners. In default `mock` mode no system commands execute.
8. Treat results as observations, not proof: NFQUEUE counters do not imply successful YouTube video; router `OUTPUT` probes do not verify a LAN client's `FORWARD` path. Missing measurements become `unknown`, never fabricated success.
9. Redact secrets and personal information. No passwords, proxy secrets, authorization headers, video tokens or unredacted packets in Git/logs.
10. All code must have tests and clear error handling. Explicitly document any unverifiable assumptions about GL.iNet firmware, kernel, procd, libc, iptables.

## Workflow

1. Implement only the owner's assignment. Check the relevant milestone notes, code and fixtures first. Ask before expanding scope.
2. Run the applicable local checks from `README.md` in WSL. For code changes, cover formatting, lint, tests and the frontend build. For documentation, check the diff, links and status claims. Report skipped checks and remaining uncertainty.
3. Submit the diff and evidence for independent technical review. Verify findings, fix confirmed issues and repeat affected checks.
4. Leave acceptance to the owner. **Do not start the next stage without explicit owner direction**, even after acceptance.

## Architecture and learning

- No premature microservices or databases. Keep Rust backend in one crate first with clear modules and traits.
- Prefer simple, explicit ownership and error types. Use Tokio concurrency only when justified; use cancellation and bounded tasks.
- Web API and UI never call arbitrary shell commands. Every future management action needs a typed operation contract and authorization.
- Add brief educational notes on key Rust choices (`Result`, `Arc`, async tasks and trait boundaries), plus rationale for any dependencies.
- Keep the mock demo reproducible in WSL and label mock telemetry explicitly. Local work must leave host and production networking and firewalls unchanged. Do not deploy to Brume.
