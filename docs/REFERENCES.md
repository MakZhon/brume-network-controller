# Referenced projects and reuse plan

These are external upstream projects, not vendored source. Claims below are based on their project documentation viewed in December 2026. **Re-check current implementation, dependencies, licenses, and releases before copying code or packaging a binary.**

| Repository | What it contains / what we want | Reuse mode | Timing |
|---|---|---|---|
| https://github.com/bol-van/zapret2 | `nfqws2`, Lua strategies, hostlists, `blockcheck2`, native engine and reference tests | External dependency + new adapter | M0–M3 |
| [DanielLavrushin/b4](https://github.com/DanielLavrushin/b4/tree/c0e524073bfbdd31ef888462285d7e7376897960) | [Watchdog](https://docs.b4core.app/docs/watchdog/), metric windows, revision checks, [Discovery history](https://docs.b4core.app/docs/internals/discovery/) and a client diagnostics model | Design reference only. Independent Rust implementation. No B4 runtime or copied code. See [M2](BNC_M2.md). | M2–M4 |
| https://github.com/avatarDD/geneva_c | Genetic DPI strategy engine, fitness/evolve, JSONL telemetry, control socket | Optional external engine with separate adapter; don't copy strategy syntax into zapret2 | M5 |
| https://github.com/avatarDD/zapret-gui | Router dashboard, engine selection, proxy routing and Telegram management ideas | Study design; targeted inspiration; no whole-codebase transplant | M1, M5–M6 |
| https://github.com/mqclass/zapret2-gui | Windows supervisor, health watchdog, auto-choice and UI/service separation | Study process supervision and scoring; not install Tauri on router | M1–M4 |
| https://github.com/StressOzz/Zapret-Manager | OpenWrt management, separate YouTube/gVideo tests, periodic scan and version UX | Study workflows, test inventory and update UX | M2–M5 |
| https://github.com/konkere/zapret2-slipstream | `blockcheck2` automation, TLS/QUIC profile scanning, backup/rollback concepts | Reference only; don't run systemd-specific automation blindly on OpenWrt | M3–M4 |
| https://github.com/Flowseal/tg-ws-proxy | Local Telegram MTProto-to-WebSocket proxy approach | Protocol and behavior study | M6 |
| https://github.com/spatiumstas/tg-ws-proxy-go | Go adaptation for embedded/OpenWrt, secret/config and WSS options | Optional managed executable after security audit | M6 |
| https://github.com/m0n5ter/ProxyRules | Destination-based proxy routing, priority failover and diagnostics via sing-box | Architectural inspiration only: currently documents OpenWrt 24.10+ and nftables, not our 21.02/fw3 baseline | Future |
| https://spec.torproject.org/pt-spec/architecture-overview.html | PT-client/PT-server responsibilities and transport-provider separation | Abstract design inspiration, not a plan to route video through Tor | Future |

## Legal and supply-chain guardrails

- Explicitly audit LICENSE and NOTICE files **at the exact commit/release being used**. Different projects can have different terms, and indirect dependencies have their own licenses.
- Keep an SBOM (name, version, upstream URL, SHA256, license, build flags, target ABI).
- Do not expose a “run untrusted remote installer” button in UI. Download to staging, validate, and require explicit consent.
- Never silently update a production device from `main`/`latest` without a pinned version and rollback image.

## Caution about user-facing claims

- A working website, HTTP 200, NFQUEUE packet count or successful TCP handshake is not equivalent to successful video playback.
- The Russian ISP may change DPI and a strategy valid today can fail tomorrow; all benchmarks are per site, protocol, region, time and version.
- Current upstream descriptions are not guarantees of Brume compatibility.
