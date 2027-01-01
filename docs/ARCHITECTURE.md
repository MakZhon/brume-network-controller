# Architecture — Brume Network Controller

## 1. Design constraints

**Chosen implementation language: Rust**, async runtime Tokio, Axum HTTP, Serde serialization, Svelte web. During M0/M1, strictly mock/local development; no physical access to the production router in Russia.

**Router:** GL.iNet GL-MT5000 with customized OpenWrt 21.02 derivative, 1 GB RAM, flash overlay, existing hand-maintained zapret2 installation. Network, memory, flash space, installed tooling and exact kernel interfaces must be rechecked in read-only preflight.

**Safety invariant:** BNC is an optional control-plane component. Its crash, removal, incomplete update, telemetry failure or UI downtime must never alter basic home routing or administration. It may own only rules it created, identified by stable chain/comment/recorded handles. Until explicit migration, current `/etc/firewall.user`, `/etc/init.d/zapret-youtube` and queue 200 are externally owned.

## 2. Component boundaries

```mermaid
flowchart TD
  UI[Local Web UI] --> API[Authenticated API]
  API --> C[Controller / Operation Coordinator]
  C --> M[Health Monitor]
  C --> R[Strategy Registry & History]
  C --> X[Strategy Evaluator]
  C --> U[Update Manager]
  C --> P[Proxy / Transport Manager]
  C --> F[Firewall Ownership Adapter]
  C --> E[Engine Adapter: nfqws2]
  E -. Later .-> G[Engine Adapter: geneva_c]
  X --> LP[LAN-side Probe]
  F --> IPT[iptables-legacy + conntrack]
  E --> NQ[NFQUEUE 200 today / test queues later]
  P --> TG[Local Telegram WSS MTProto]
  P -. Later .-> VPN[WireGuard / AmneziaWG / sing-box]
```

### EngineAdapter

Capabilities are discovered rather than assumed. `nfqws2` and Geneva have different strategy formats and semantics; they are *not* interchangeable by string substitution.

```rust
// Architectural sketch, not a finished production trait.
// Use `async-trait` if object-safe dyn dispatch is needed.
#[async_trait::async_trait]
pub trait EngineAdapter: Send + Sync {
    async fn inspect(&self) -> Result<EngineStatus, InspectError>;
    // Mutations belong to future milestones, behind separate privileges.
}
```


`EngineStatus` must report binary/Lua version pairing, active queue, actual argv, process identity, startup provider, last exit and ownership metadata. For `geneva_c`, a separate adapter may use its JSON-lines events/control socket.

### FirewallAdapter

Core operations: `Inspect()`, `Diff()`, `Validate()`, `ApplyTransaction()`, `RollbackTransaction()`, `EnsureOwnedRulesOnly()`. Never run `iptables -F`, replace all FORWARD rules, assume nft/iptables equivalence, or flush GL.iNet-managed chains. Protect every rule with ownership markers, bounded scope and an exact inverse.

The controller must not modify existing queue 200 until an explicit, reviewed migration. Geneva experiments are isolated: another queue, specific source/target constraints, or a separate test environment. Concurrent engines are allowed only for *provably disjoint traffic*, not by default.

### HealthMonitor / Probe

[Probe Live](PROBE_LIVE.md) is an explicitly selected Linux mode in the same
binary. It builds a separate Axum router on IPv4 loopback. Only the static
dashboard and a mode marker are public. The API shares request authorization
and random secret generation with M3C; it never initializes the management
store, SQLite, collectors, engine adapters or site probes. One worker owns a
receive-only source and transient parser state. It publishes counters and
bounded reports to the owning tab. Start requires exact addresses in the
operator's LAN scope. Activation follows successful socket filter installation.
No packet trace, name history or result is persisted. Offload and capture gaps
limit conclusions. No result affects incidents, strategy ranking or revisions.
One owner-scoped decision receipt permits an exact retry until the next
start or clear. Live checks initial TCP sequence numbers before classification.
Tuple-local gaps affect matching attempts; unlocated losses affect the window.
Bounded diagnostic milestones survive truncation of the 128-event display.
The Replay validator and its synthetic contract remain separate.

The [M2 design](BNC_M2.md) separates the M1 read journal from measurement history. One collector owns the measurement state. API handlers read snapshots. No GET feeds the incident classifier. M2A models this without a scheduler. M2B and M2C remain local and synthetic. The following table describes the longer-term design.

Three independent levels:

| Level | Measurements | Limits |
|---|---|---|
| Process and firewall | process, config, queue existence, rule packet deltas, CPU/RAM | Does **not** prove site availability |
| Passive network | TCP handshakes, retransmits/resets, QUIC Initial/retries, conntrack | Encrypted content and causal DPI attribution not visible |
| Active end-to-end | baseline Internet, web/API, **real video bytes** through selected route, time-to-first-byte, throughput | Needs properly scoped, non-expired media test; results depend on CDN and probe location |

Record each observation with dimensions: `timestamp`, `probe_id`, `client_path`, `protocol`, `destination_class`, `engine_version`, `profile_hash`, `result`, `duration`, `reason`, `sample_size`. Do not claim `blocked_by_dpi=true` solely from missing responses.

LAN workers: optional lightweight probe on the RF computer can traverse the existing `FORWARD` path while BNC aggregates results. The controller's own `curl` goes through `OUTPUT`; label it separately and do not compare as equivalent.

### Strategy scoring

Separate **eligibility** from **ranking**:

- Eligibility: repeated successful payload download, threshold for throughput and latency, no harmful regression to general Internet, valid engine features.
- Ranking: recent pass rate, throughput, stability, resource overhead, number of successful independent tests.
- Prefer the current `champion` unless a `challenger` wins a controlled A/B comparison by a configured margin. Never promote based on a single HTTP 200, SYN-ACK or NFQUEUE counter.
- Distinguish TCP YouTube site/API, TCP Googlevideo, UDP QUIC and (later) Telegram; each can fail independently.
- Do not use global raw packet volume as the strategy's success percentage. Strategy attribution requires either per-profile test episodes or trustworthy per-rule telemetry.

## 3. Health and recovery have separate state machines

**M2 observes.** Each source, client path and address family has an independent baseline. In [M2B.1](M2B_1_RUST.md), one cycle supplies both controls and a single network vote for the stream. Each declared `(service_id, check_id)` has its own window within that stream and active revision. Missing or unsupported observations, superseded data and stale snapshots are distinct from measured failures. A fresh TCP pass does not imply a QUIC pass.

An eligible failure raises suspicion. Three failures within the latest five accepted cycles open a service incident, or a scoped network incident for a failed baseline. Three consecutive eligible passes close it. These are simulation defaults. See the [examples](M2_CASES.json) for exact expected transitions.

**M3–M4 may act later.** A separate coordinator can move from diagnosing to candidate selection and validation, then promotion or rollback. Manual overrides take priority. Consider a 30-minute cooldown after rollback. Allow at most one active candidate test and one pending firewall transaction. Never act on an unclassified failure, common outage, stale configuration or incomplete evidence. No write operation is part of M2.

## 4. Transactional application / safe remote operation

**Never rely on `nohup`**: this Brume lacks it. Design a supervised daemon with `procd` and a durable *pending operation ledger*.

1. `PREPARE`: capture exact current managed rules, active engine and config hashes; record last-known-good in persistent state.
2. `STAGE`: download or prepare separate engine/profile; validate syntax and dependencies; allocate nonconflicting queue in test environment.
3. `ARM_ROLLBACK`: **verify** an independent recovery actor can restore the old configuration, even if API or SSH closes. Persist transaction ID, deadline and inverse diff; install recovery-at-boot hook.
4. `APPLY_CANARY`: only scoped test traffic while production stays with champion, where feasible.
5. `VERIFY`: test actual downstream connectivity from LAN, plus remote management reachability; compare with baseline.
6. `PROMOTE`: route *new* connections to the new engine; leave old engine available until draining or cooldown. Avoid mid-flow remapping.
7. `COMMIT`: only after checks pass, remove rollback reservation and keep previous release.
8. `ROLLBACK`: on timeout, regression, restart or boot with an unfinished transaction; restore only controller-owned changes.

`NFQUEUE --queue-bypass` is a safety property for absence of consumer, but it does not restore bypass correctness if the ISP still blocks the original traffic. Define expected fail-open/fail-closed behavior per service, never globally.

The controller cannot honestly promise truly seamless updates: established flows may still break, depending on conntrack state, netfilter order and active desynchronization. Aim for *minimal disruption with tested automatic rollback*.

## 5. Engine release/update lifecycle

Maintain **complete release bundles**, each including matched `nfqws2` binary, Lua libraries, feature manifest and hashes. Do not mix Lua from one release with binary from another.

```text
/opt/bnc/releases/zapret2/<version>/
  bin/nfqws2
  lua/
  manifest.json
/opt/bnc/state/{active-release,previous-release,pending-update}
```

Update stages: discover new release → retrieve metadata → verify trusted source and hashes → unpack to staging → architecture/API check → test binary and Lua loading → controlled canary → promote new connections → observe → commit or rollback. Pin artifacts and avoid `curl | sh` on a live gateway. Do not automatically flash GL.iNet firmware.

## 6. Telegram proxy module

Deploy `tg-ws-proxy-go` as a separately supervised service, listen on LAN only (e.g. router LAN IP and configured port), generate/rotate secrets with restricted permissions, expose a client connection link in UI, and monitor upstream WSS and MTProto DC availability separately.

- The official Telegram app needs a **one-time MTProto proxy configuration** for this local proxy. This does not transparently intercept all Telegram traffic from all LAN devices.
- A route-based transparent solution is a later, separate feature with extra DNS/IP/policy complexity and possibly a tunnel.
- Voice/video calls may need different paths; do not claim automatic support.
- Strict TLS certificate validation and allowed-upstream selection are release gates; community fallback lists are untrusted configuration inputs.
- Never expose proxy management endpoints, secrets, or admin UI on WAN by default.

## 7. Storage, auth and telemetry

- Router: RAM ring-buffer for raw events, rotated/size-capped JSONL diagnostics; small bounded persistent config/aggregates (e.g. compact snapshots or a small embedded store if justified), write at intervals not per packet.
- Do not collect complete PCAP continuously. On demand: bounded duration, max bytes, only relevant ports/IPs; warn about secrets, local clients and ephemeral tokens.
- UI/API bound only to known management/LAN interface (never `0.0.0.0` by default), authenticated sessions and CSRF safeguards, fixed-verb API and per-operation audit records.
- Redact proxy secrets, IPs/user identifiers in exports where practical. Installer must not interfere with existing LuCI admin authentication.
- No kernel flow-offloading change without explicit review. Hardware/software offloading may bypass NFQUEUE, so report it in diagnostics.

## 8. Proposed repository layout (Rust)

```text
vpn-gateway/
├── README.md
├── AGENTS.md
├── controller/                      # Rust crate (single service)
│   ├── Cargo.toml
│   ├── src/
│   │   ├── main.rs                 # CLI, config, lifecycle
│   │   ├── api/                    # Axum handlers and DTOs
│   │   ├── domain/                 # typed states, models, errors
│   │   ├── platform/               # inspector traits, fixtures, later OpenWrt
│   │   ├── engines/                # nfqws2 read-only adapter, Geneva later
│   │   ├── health/                 # deterministic incident classifier
│   │   ├── collector/              # mock replay, RAM metrics, published snapshots (M2B)
│   │   └── store/                  # bounded in-memory events
│   └── tests/fixtures/             # fixture-based integration tests
├── web/                            # Svelte + TS + Vite static UI
├── docs/                           # architecture, roadmap, references
├── examples/                       # mock-only config
├── scripts/                         # local dev scripts
└── packaging/openwrt/              # future; no live deployment now
```

Start with one Rust crate rather than an artificial multi-crate workspace. Refactor into crates only once meaningful independent library boundaries arise.

## 9. Development / deployment separation

Development and CI run in WSL/Linux with `cargo test`, `cargo clippy`, a mock engine, static command-output fixtures and (later) a disposable isolated OpenWrt test environment. The production router **must not be contacted or experimented on** during M0/M1. Prepare ARM64 binaries offline only after local tests. Any production validation needs a separately approved plan and a reliable independent recovery path.
