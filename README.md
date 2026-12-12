# Brume Network Controller (BNC)

**Status:** architecture / planning; no production installation has been performed.

A small, self-hosted control plane for the GL.iNet Brume 3 (GL-MT5000), starting with the existing zapret2 installation. BNC monitors connectivity, tests and compares DPI-bypass strategies, maintains a known-good configuration, offers a local web dashboard, manages engine updates with rollback, and later controls an optional local Telegram proxy and transport-based routing.

## Current development policy (December 2026)

- **Default mode: `mock` and loopback-only API (`127.0.0.1:8787`).**
- `linux-lab` mode is reserved for explicitly isolated Linux test environments.
- `openwrt` mode must remain **disabled/not deployed** during M0/M1.
- No SSH, SCP, remote network probes, firewall edits, daemon restarts, or package installation on the production Brume.
- The first milestone is a fully local Rust+Svelte read-only application; availability measurements on real router are out of scope.

## Primary outcome

Restore and maintain YouTube access from desktops, laptops and phones behind the Brume without per-client configuration changes. Keep the main gateway working, even when a test, update or agent process fails. TV compatibility and multimedia playback are separate concerns and outside the initial release.

## Initial environment (verify before deploying)

- GL.iNet Brume 3 / GL-MT5000, customized OpenWrt 21.02-based firmware, `iptables-legacy`/fw3, `procd`.
- LAN `br-lan` (`192.168.0.1/24`), WAN `eth1`.
- Existing `nfqws2` under `/opt/zapret2`, invoked with `@/opt/zapret2/youtube-working.args`.
- NFQUEUE **200** handles first outbound TCP/443 and UDP/443 packets from `br-lan` to `eth1` (current broad iptables rules).
- Existing startup script `/etc/init.d/zapret-youtube` and `/etc/firewall.user` script: **do not modify or take ownership automatically**.
- The administrator may be connected remotely through a PC in Russia. No update or rule test may risk cutting off that access without an independent, verified recovery path.

These are *starting assumptions* from earlier diagnostics, not immutable facts. The first implementation must discover and validate the actual state in **read-only** mode.

## Product modules

| Module | Responsibility | First release |
|---|---|---|
| Dashboard | Show active engine, rule status, checks, incidents, versions, and resources | Read-only |
| Health Monitor | Distinguish basic Internet outage, YouTube web/API failure, video delivery issues, TCP/QUIC anomalies | Observe |
| Strategy Registry | Store candidate profiles, tested versions, check results, last-known-good | Read-only import |
| Strategy Runner | Supervised tests using blockcheck2 / engine-specific probes | Manual tests later |
| Controller | Incident state machine, policy decisions, cooldown, validation, rollback | Dry-run first |
| Engine Adapters | Manage `nfqws2`, later `geneva_c` | `nfqws2` read-only initially |
| Firewall Adapter | Own *only* BNC-created rules; check chains and ownership; iptables-legacy first | Inspect first |
| Update Manager | Check, stage, verify, smoke test, activate and roll back engine versions | After safe switch |
| Telegram Proxy | Local MTProto/WSS proxy, secret and client-connection instructions | Optional later |
| Routing / PT Providers | Optional WireGuard/AmneziaWG/sing-box later; no transparent proxy by default | Future |

## Deployment architecture

```text
                      Home LAN clients
                   (PC / laptop / phone)
                              |
                      Brume LAN bridge
                              |
               +--------------+---------------+
               |                              |
        Existing firewall                BNC controller
       iptables / NFQUEUE               (Rust + procd)
               |                              |
        zapret2 / nfqws2                Local Web UI
               |                        Health Monitor
              WAN                       Strategy Registry
                                         Version Manager
                                         Telegram Proxy adapter

   Optional LAN probe (Windows/Linux PC): validates actual FORWARD path.
   Optional NAS: long-term metrics and backups; never required for routing.
```

**Critical distinction:** probes originating *on the router* traverse `OUTPUT`, while client traffic currently traverses `FORWARD`. A router-only HTTPS probe cannot establish that the real client path through NFQUEUE works. The first serious end-to-end probe should be an optional LAN-side worker, with tests directed through the normal gateway.

## High-level design choices

- **Rust** (Tokio + Axum + Serde + tracing) for a cross-compiled controller, no JVM, Docker or Node runtime on the router.
- **Static SPA UI** built off-router (TypeScript + Vite; Svelte suggested) and embedded in or served alongside the controller. UI only on LAN / authenticated administrative path.
- **Platform adapters:** `iptables-legacy/fw3` first, `nftables/fw4` only when explicitly added and tested.
- **Process lifecycle:** `procd`, not `nohup` or bare background processes; tests and rollbacks survive an SSH disconnect.
- **Storage:** compact append/rotate event logs; bounded persistent aggregates/configuration; avoid continual writes to flash.
- **API:** authenticated fixed operations, no endpoint for arbitrary shell commands or unsanitized strategy interpolation.
- **Security:** proxy secrets never in logs; no default WAN bind; explicit user confirmation for changes.

## Success criteria for initial production MVP

1. Dashboard displays exact current state from the real Brume without modifying it.
2. Status distinguishes packet matching NFQUEUE from verified end-to-end playback/download success.
3. System detects and logs a simulated connection degradation without restarting `nfqws2`.
4. A candidate strategy can be tested in a controlled environment and compared fairly with the active version.
5. Every mutation is transactional, auditable and recoverable after process exit, SSH disconnection or reboot.
6. Existing YouTube connectivity, RustDesk reachability, DHCP, routing, UniFi and NAS remain unaffected.

## Non-goals of v1

- No automatic rewriting of the router's WAN/LAN, VLAN, NAT, DHCP or DNS settings.
- No inference that a packet was blocked merely because it was not answered.
- No guarantee of truly zero-interruption upgrades for long-running connections.
- No always-on packet capture and no recording full HTTPS payloads.
- No immediate `geneva_c`/`nfqws2` concurrent processing of the same packets.
- No assumption that a Telegram local proxy automatically handles calls or transparently proxies every app.

## Start here

1. Read `docs/ARCHITECTURE.md` for boundaries, engine interfaces, state machine and rollback protocol.
2. Read `docs/ROADMAP.md` for implementation increments and acceptance tests.
3. Read `docs/REFERENCES.md` for source projects, reuse classification and licensing checklist.
4. Read `AGENTS.md` before using an AI coding agent.
5. Build and test **only locally in WSL using mocks and isolated lab environments**. The production Brume is physically remote in Russia and must not be used for experiments or read-only collection until the owner explicitly authorizes a particular remote operation.

## What the repository currently contains

This bundle is a project **specification and directory skeleton**, not a working daemon, installer or UI. The scaffold's directories deliberately contain `.gitkeep` placeholders until features are implemented.
