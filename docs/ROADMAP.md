# Roadmap — deliver in small, reversible increments

Each stage ends with a review and a concrete acceptance gate. Never combine first-time firewall ownership, engine upgrade and Telegram proxy deployment in one release.

## M0 — Discovery, snapshot, baseline (read-only)

**Goal:** model and prepare read-only discovery tools **offline**. Real-router snapshot deferred until explicitly authorized.

Deliverables:
- Versioned **fixture schema** for `uname -a`, OpenWrt/GL.iNet metadata, binary and Lua versions, boot services, `iptables-save` (sanitized), route interfaces, queue counters, free memory/flash, procd capabilities. Live capture is out of scope.
- **Documented assumptions** about `/etc/firewall.user`, `/etc/init.d/zapret-youtube` and queue 200; no SSH or live inventory yet.
- Written future backup/restoration checklist; do not attempt remote backup in M0.
- Local fixture set for development; threat/safety checklist.

Acceptance: zero network changes on host and Brume; deterministic fixtures and validated parsers; no remote connection attempts or secrets in repo.

## M1 — Read-only controller + UI (first useful release)

- Rust/Tokio/Axum service developed in local WSL mock mode; `procd` supervision design deferred to later offline integration tests.
- Embedded static web UI: engine state, matched NFQUEUE counters, interfaces, uptime, CPU/RAM, current profile and release hashes.
- Loopback-only read-only REST API; mock mode clearly labeled. Production authentication design is mandatory before any LAN exposure.
- Bounded logs and health history; clear distinction between packet count and verified successful request.
- Mocked local development and integration tests.

Acceptance: UI works with mock running/stopped `nfqws2`; stopping UI does not alter routing; API listens on loopback only; unit tests and frontend builds pass. Real OpenWrt supervision/auth validation is deferred.

## M2 — Service health and incidents

The [M2 plan](BNC_M2.md) describes the proposal. [M2A task](OPENCODE_M2A.md) and [20 example traces](M2_CASES.json) are planning inputs. Applying this documentation grants no access to production, starts no implementation work and leaves the M1 contract intact.

| Step | Scope | Acceptance |
|---|---|---|
| M2A | Deterministic Rust model and fixture replay | Detect path-specific incidents, reject duplicate and stale revisions, distinguish missing data and recovery. No real I/O. |
| M2B | Independent mock sampler, bounded RAM aggregates and read-only views | Progress without a browser. Repeated GETs add zero samples. Validate retention with virtual time. |
| [M2B.1](M2B_1_RUST.md) | Typed check catalog, `GET /api/v1/checks`, synthetic YouTube and Discord monitoring | One shared network vote per stream and cycle. At 150 s voice recovers while video degrades. Preserve all five M2B scenarios and bound both metric windows. |
| [M2C](M2C.md) | Svelte health matrix, evidence and incident timeline | Label mock data, scope and freshness. A stalled video is visible while the homepage still works. |
| [M2D.3](M2D_3.md) | Loopback H3/H2 transfers, embedded live Dashboard, read-only OpenWrt adapter and ARM64 build | Observe fallback and independent H3 recovery. Owner hardware validation pending. Optional OUTPUT profile does not validate client FORWARD. |
| [M2D.4](M2D_4.md) | WSL page checks, DNS and independent TCP/H3 attempts | Configurable sites and `ui_polls_per_minute`, including manual refresh. |

Keep M2A–C on deterministic data and loopback only. Reserve optional capped capture/export for a separate diagnostic decision after lab validation. No always-on collection or automatic remediation. A failed control group on one path must never be reported as proof of provider blocking.

## M3 — Manual strategy evaluator and safe apply

### Зондирование по IP (отдельная работа внутри M3)

- **Автономный [probe_replay](PROBE_REPLAY.md): независимое техническое ревью завершено, R1 закрыто.**
  Ранний DNS-ответ или ServerHello перед запросом в существовавшем потоке
  оставляет попытку без оценки. Подтверждены 14 Rust-тестов примера, 65 CLI-проверок,
  внешний oracle 630/630 и побайтовое совпадение отчётов Home и Control.
- **Интеграция:** общий анализатор Rust, авторизованный разбор в `manage-local`
  и экран Svelte с фильтрами и сравнением реализованы и проверены локально.
  Независимое ревью интеграции Replay завершено: R1 (фильтр клиентов)
  и R2 (время до ошибки DNS, в том числе контроль 0 мс) закрыты.
  Ручная приёмка владельцем открыта.
  Нумерация M3F сохранена, M3F.7d не начат.
- **[Probe Live](PROBE_LIVE.md):** реализованы отдельный режим Linux,
  фильтр точных IP, анализ пакетов, ограниченные сеансы и сравнение A/B.
  Локальные проверки используют синтетические пакеты, тестовые двойники
  и loopback. По R1–R4 добавлены повтор решения, локализация пропусков,
  проверка рукопожатия и отдельные вехи длинных потоков. Независимое
  повторное ревью закрыло R1–R4. По R5 реализована ограниченная история
  для поздних ошибок ICMP/ICMPv6 и локальная оценка неоднозначных цитат.
  Повторное ревью R5 и приёмка Live владельцем открыты.
  Доступность AF_PACKET, видимость при offload и нагрузка на Brume
  не проверены. Любой реальный сбор требует отдельного решения. M3E остаётся открытым.
- **Диагностика подмены и фильтрации DNS (план).** При наличии сохранять A/AAAA,
  CNAME, TTL, RCODE и EDE, учитывать DNSSEC и сопоставлять ответы с подключениями
  клиента. Сравнение с независимым контрольным источником — только с отдельного
  разрешения. Учитывать различия CDN, кэш, шифрованный DNS и неполные наблюдения.
  Различать заявленную резолвером фильтрацию, подозрительную аномалию и недостаток
  данных. Расхождение IP само по себе не доказывает блокировку.
- Для разных сайтов и приложений в будущем предусмотреть подготовку черновика
  сервиса из наблюдений, общие настройки пресетов, импорт с визуализацией
  и испытания стратегий. PostgreSQL остаётся за пределами MVP.

**[M3A](M3A.md) implemented locally:** `make internet` reads saved `.args` copies and
optional owner labels by SHA-256 at startup. The UI compares visible groups and
keeps the last 30 WSL observations per site for this run. No profile attribution.

**[M3B](M3B.md) implemented locally:** read-only trial import, per-revision comparisons
under matching conditions, explicit exclusions and browser-side JSON reports. Imported
bindings are declarations, not device verification.

**[M3C](M3C.md) implemented on an isolated local stand:** `make manage` enables
authenticated preview, manual switching, confirmation and independent timed recovery
of a local pointer. No engine runs. The next hardware check requires separate
authorization for read-only observation. Process ownership, effective configuration,
procd recovery across reboot, LAN client validation and supervised media trials remain open.

**[M3D](M3D.md) implemented locally:** one read-only OpenWrt Dashboard for
device and queue observations, ordered disk groups, optional OUTPUT page checks
(`BNC_SITES`) and browser-only manual notes. `BNC_PROFILE` independently enables
the file check. Hardware validation by the owner remains pending.

**[M3E](M3E.md) local candidate.** Optional paired OUTPUT observations on a
single resolved IPv4. The owner controls the experimental rule window separately.
Hardware validation is pending. The controller never manages FORWARD or the
external engine. Counter changes do not select a strategy or enter trial scores.

**[M3F.1–4](M3F.md) implemented locally:** offline validation, synthetic matching, explanations, adapter preview, active plan comparison and a tab-local draft editor.
M3F.4 keeps drafts in tab memory only. M3F resolves an M3A `copy_id` and one-based
`group`, rejects `partial` or unavailable copies and cannot verify traffic handling.
Editing a draft leaves the M3C pointer unchanged.

**M3F.5:** local verification and independent technical review complete. M3G still
requires the owner's manual UI acceptance (M3F Demo). Separately, confirm removal
of temporary M3E rules before another hardware experiment.

| Step | Deliverable | Acceptance |
|---|---|---|
| M3F.1 | Composite service/component keys, filters, bindings and M3A groups by copy ID and group number | Four example rows, no ambiguity between two web components, invalid references reject the whole preview. |
| M3F.2 | Named lists, domain exact/suffix, IPv4/IPv6 prefixes, selectors, local exclusions, ports and explicit protocol | YouTube by name and synthetic Discord Voice without a name. Pending evidence can defer decisions. Conflicting equal priorities give a witness; full coverage gives a warning. |
| M3F.3 | One validated plan for matching, trace and zapret2/nfqws2 capability checks | Local `m3f_plan explain`, `project` and `diff`; shared M3A snapshot for both catalogs. Device behavior unverified. |
| M3F.4 | Svelte draft editor in authenticated `manage-local` on Linux/glibc | Import temporary copies, manage dependencies, explain and compare with Rust, undo or reset. No publication. |
| M3F.5 | [Isolation matrix](examples/m3f5/matrix.json), authenticated loopback, CLI and Chromium | Only Video TCP changes group across ten queries. Check import, assignment, undo and reset. |
| [M3F.6](M3F.md) (implemented locally) | Embedded zapret2 catalog, typed call validation and synthetic inventory checks | Independent fixture covers 26 functions, 86 method-specific keys and declared groups. Reject unknown methods and unsupported inputs. Name missing dependencies; incomplete evidence stays unknown. |
| [M3F.6a](M3F.md) (implemented locally; independent technical review complete) | Typed offline validation of 86/86 method-specific parameters in the BNC subset | Check the seven additional pairs, strict structured values and the corrected numeric position for `fakeddisorder.seqovl`. |
| [M3F.6b](M3F.md) (implemented locally; independent technical review complete) | Seven shared parameter groups for one offline call | 34 documented keys, 31 available in the BNC subset. Verify transport, event, dependencies and method membership. |
| [M3F.6c](M3F.md) (implemented locally; independent technical review complete) | Eight typed symbolic markers across seven single fields and four lists | Preserve numeric calls and intersect TCP marker contexts across fields, event and explicit payload. |
| [M3F.6d](M3F.md) (implemented locally; independent technical review complete) | Separate `oob.urp` type alongside the 11 existing `position`/`positions` pairs | Preserve omission and numeric reports; check boundaries and wrapped markers. [Audit](M3F6_PARAMETER_AUDIT.md): 26 methods, 86 own keys, seven groups, 31 of 34 shared fields available. |
| [M3F.7a](M3F.md) (implemented locally) | Offline Rust snapshot and ordered calls with explicit resource sources, inventory and separate active binding assessment | Validate from scratch; identify the misplaced producer. Independent technical review complete; R1 closed. |
| [M3F.7b](M3F7B.md) (implemented locally) | Linux/glibc manage-local SQLite library, migrations, immutable revisions, derived resource references, bounded audit and authenticated HTTP API | Independent technical review complete; R1/R2 closed. Owner acceptance open. No SQLite on the musl target. |
| [M3F.7c](M3F7C.md) (implemented locally) | Svelte library and builder for 26 methods, shared previews, resource references and version history | Saving and assignment are separate. Independent technical review complete; R1–R4 closed. Owner's first walkthrough and acceptance open. |
| M3F.7d (planned) | Integration and manual acceptance, including the [method preview criteria](M3F.md) | Reopen a saved copy after restart. Assigning it in the draft changes exactly one rule; neighbors retain their assignments. |
| M3F.8 (planned) | Structured offline subset import, dependency bundles, missing resource diagnostics, export preview and synthetic search results linked to the library | Reimport preserves meaning and order. Unknown parts stay visible and block application. Repeated results reuse the same strategy. |
| M3G | Supervised engine control and independent recovery in isolation after manual UI acceptance and explicit owner direction | Verify revision, rollback on timeout, process loss and reboot before hardware use. |
| M3G.1 (planned, separate approval) | Controlled real-site trial in a test environment with a reproducible problem | Compare two revisions of an owner-built strategy and a control, verify restoration. |
| M3H | Persistent installation and opt-in migration | Validate startup, LAN canary, removal and recovery. Keep external rules under owner control. |

**M3F.6:** independent technical review complete; R1–R4 closed in catalog
revision `bnc-2026-12-27.2` (79 of 86 method-specific parameters).

**M3F.6a:** independent technical review complete with no findings for revision
`bnc-2026-12-28.1`. All 1,899 CLI checks passed (194 accepted, 1,705 rejected).

**M3F.6b:** independent technical review complete. R1 closed in `groups-2026-12-28.2`.
All 1,276 CLI checks and the field description checks passed. The 182 method/group
combinations covered 96 declared links and 86 rejected combinations.
Owner UI acceptance (M3F Demo) and M3E hardware validation remain open.

**M3F.6c:** independent technical review complete with no findings.
All 3,526 CLI checks in `m3f6c_oracle.py` passed (`list`: 1, `show`: 26,
`check`: 2,479, `rejected`: 1,020).
`positions-2026-12-28.1` validates one call. Physical byte positions remain
unresolved; `data` requires context verification even with a single candidate.
The single-call validator leaves cross-call dependencies and output name conflicts unchecked. Synthetic
inventory matches do not verify engine behavior or release compatibility.

**M3F.6d:** R1 closed. A valid `urp` now preserves group diagnostics on malformed
calls. All 716 CLI checks in `m3f6d_oracle.py` passed (`list`: 1, `show`: 26,
`check`: 338, `rejected`: 351). M3F Demo and M3E hardware verification remain open.

**M3F.7a:** independent technical review complete; R1 reproduced and closed.
For `data`, an explicit protocol excluded by every step now yields
`incompatible / no_applicable_step`. The external oracle passed 596 cases
(228 `assess`, 179 `check`, 189 expected rejections), including 200 R1 cases
with 26 protocol exclusions. Local WSL checks passed: 33 zapret2 Rust tests
(five strategy tests), 13 strategy CLI tests, 32 previous Python tests and
unchanged oracle totals of 495, 1,899, 1,276, 3,526 and 716. `make test`
passed 249 Rust and 42 frontend tests. `make lint`, `make build` and `make brume`
passed locally. Cross-compilation provides no hardware evidence. Owner acceptance, M3F Demo
and M3E verification remain open. `m3f_methods` still checks one call
within 16 KiB; only `m3f_strategy` checks ordered links and shared names.

The agreed [M3F.7 mockup](mockups/Brume-M3F7.html) is a visual reference.
M3F.7d and later stages require separate owner direction. The M3F.7 builder must
support symbolic markers alongside numeric positions, both individually and in
lists, and explain why unknown markers are rejected. Keep `service_id` and
`component_id` separate and retain M3A copy/group references. Future assignments
must record the tested revision and dependencies automatically, without manual
hash entry. Revalidate after file replacement or group reordering. M3F.6 embeds
JSON method descriptions. M3F.7a revisions are positive fixture numbers only.

**M3F.7c review.** The synthetic API oracle reproduced and then verified
fixes for revision counts, ambiguous labels, the rule retained after draft
cancellation and mobile marker clipping at 1440, 1280 and 390 px.
Separate Chromium runs with local HTTP and temporary SQLite confirmed
the pinned v1 after restart and the full marker label on mobile.
The updated UI distinguishes duplicate names with `manual-strategy-N` while
retaining `user-N` in HTTP and SQLite. The updated oracle passed at all three
widths, along with 256 Rust and 51 Node tests. Owner acceptance, M3F Demo and M3E remain open.

**M3F.7b review.** R1 preserves confirmations when shared list definitions
are reordered. R2 checks contiguous revision histories, step array shape and
length, and selected revisions against their rules on open. The independent
oracle reproduced both findings (39 SQL, 50 HTTP) and passed after the fix
(39 SQL, 57 HTTP). WSL checks passed: 13 library HTTP tests, 7 library Rust
tests, 256 Rust and 42 frontend tests overall in `make test`, all six prior
CLI oracles, 45 earlier Python tests, lint, host and musl builds.
Owner acceptance, M3F Demo and M3E hardware verification remain open.

**M3F.7b storage.** The WSL prototype preserves exact version assignments,
including disabled rules. Local tests covered competing writes, rollback,
quotas, process restart and M3C availability under contention. See the
[measurements and limitations](M3F7B.md). No installation on Brume.
Resource files and trial history remain deferred. Keep the router autonomous
per [architecture §7](ARCHITECTURE.md). Before device use evaluate ARM64 musl
SQLite support, memory and flash costs and power-loss recovery.

**Future trials (separate assignment).** Bound raw events in memory; retain
trial summaries and aggregates under age and size caps. Avoid per-packet writes.
Link series and individual attempts to immutable strategy revisions. Record
engine and dependency versions, target, rule, distinct `service_id` and
`component_id`, network, source, path, protocol and time per series. Keep raw
outcome, observations, control state and exclusion reason per attempt; distinguish
incomplete, skipped and failed attempts. Reuse [Rust trial criteria](../controller/src/strategies/trials.rs).
For a selected period show last success and successes divided by comparable
counted attempts, or “Нет данных” with no denominator. Separate synthetic and
real observations, TCP and QUIC, OUTPUT and FORWARD, and different versions.
Show validation separately from trials; avoid a strategy-wide `is_working` flag.

Defer all PostgreSQL work until the full MVP is complete. Only then study it
separately in WSL with the same synthetic
series or explicit offline import of anonymized records. Practice migrations,
foreign keys, transactions, idempotent reimport, indexes, window functions and
`EXPLAIN ANALYZE`. Compare SQL and Rust reports on identical series. The MVP
must avoid router dependency on a PC, dual writes and background synchronization.

**M3F.7 preview acceptance (plan only):** from a rule, open a strategy and
understand each step, distinguish resource preparation from sending, and see
labels and diagrams change with edits. Provide the same explanation on method
cards for all 26 methods. Reuse views for boundaries and ranges, extra messages,
resource cloning, HTTP changes, TCP windows and sample lengths; text is sufficient
where appropriate. Show ordered inputs and results, identify missing information,
label samples as synthetic and avoid invented resource contents or delivery claims.

**YouTube Video TCP — proposed workflow.** Until engine control, only local
draft and library actions with synthetic results are available in this workflow.

1. Open `youtube-video-tcp` and choose **Find a strategy**. Inspect candidate
   parameters, follow progress or cancel.
2. Record a successful probe against the known revision. For a new supported
   variant, offer **Save to library** with its source and tested parameters.
   Parse external tool output separately and check compatibility; assume no JSON contract.
3. Saving changes no assignments. Explicitly assign the variant to `youtube-video-tcp`
   in the draft. The diff leaves `youtube-video-quic`, YouTube Web and Discord
   unchanged. Show that a probe of `r1.googlevideo.com` covers only one host in the rule.
4. With engine control, request trial application separately, confirm after
   verification and optionally pin the revision.

**M3G.1 (future only).** This plan authorizes no real trials. Require a
separate owner decision, a test environment reproducing the problem and,
before another hardware experiment, M3E verification that temporary rules
are gone. Protect external queue 200 and serialize competing trials.
Keep **«Сохранить»**, **«Проверить»** and **«Применить»** separate. The owner
builds a strategy from scratch, saves and tests v1, edits parameters, saves
v2 and compares both on the same target under comparable conditions. A built-in
candidate alone cannot satisfy acceptance. Link each attempt to its exact
revision, dependencies, protocol and path. Record the control, expected content
retrieval, repeatability and restoration after completion, cancellation or
failure. Separate controller probes from client browser observations. JSON
validation, HTTP 200 and queue counters cannot establish page availability.
Report an inconclusive result without a reproducible issue or comparable data.
M3H installation and recovery, full M3 and guarded M4 retain their existing gates.

The following goals and acceptance gate apply to full M3:

- Import profiles with engine-version metadata and hashes.
- Keep successful profiles and trial history by target, protocol, path, network, time and revision. Compare equivalent conditions only. Inconclusive runs and common outages must not penalize a profile.
- Check the expected configuration revision before any future write or rollback. Preserve intervening operator changes.
- Let the user start a bounded, sequential search with supervised `blockcheck2` and custom real-video probes. Try known successes first, then sample distinct strategy families.
- Serialize competing trials across requests that share an engine or can affect each other’s measurements. A second request must wait or report that a trial is in progress.
- Repeat baseline and candidate probes. Compare success rate, useful bytes transferred, throughput, latency and resource cost.
- TCP success leaves QUIC unverified. OUTPUT cannot validate FORWARD. Synthetic Discord Voice checks cannot verify a call.
- Require user approval for trial application. Recheck the full configuration and control rules before user confirmation. Limit transactions to **BNC-created** firewall rules.
- Verify independent automatic rollback and recovery after restart or reboot. Audit every change.

Acceptance: canary failure restores last-known-good; simulated SSH loss and controller crash do not strand the gateway; pre-existing queue 200 rules not duplicated or deleted.

## M4 — Autonomous recovery (guarded)

- Start with recommendations on sustained degradation of a specific component. Set Brume thresholds and hysteresis from local evidence.
- Re-test known successful alternatives before broad search.
- Separate TCP/QUIC decisions; do not globally block UDP/443 as an automatic first step.
- Require separate opt-in for unattended apply. Honor pins and exclusions, enforce cooldown and retry limits, notify the owner and retain M3 rollback safeguards.

Acceptance: no repeated flip-flopping; no changes during unclassified full Internet outage; user-pinned profile stays pinned; evidence of measurable benefit is recorded.

## M5 — Version manager and Geneva adapter

- Stage complete release bundles, including matching Lua libraries.
- Trusted source/checksum verification, compatibility preflight, smoke tests, A/B queue isolation where supported.
- Observe/roll back updates; restore prior version after reboot with pending transaction.
- Integrate `geneva_c` control/events/evolve as **optional, separate engine**, not simultaneous same-flow middleware.
- Rate-limit genetic searches to fit the Brume and prefer offline/lab evaluation where practical.

Acceptance: corrupt/unsupported release rejected before activation; failed upgrade returns old release without changing network settings; successful upgrade measured end-to-end.

## M6 — Telegram local proxy and routing providers

- Before designing a DNS cache, investigate the actual firmware's dnsmasq, ipset and conntrack capabilities. Use [b4](REFERENCES.md) as a design reference for per-client DNS observations, TTL expiry, ambiguity on shared CDN addresses and route selection before the first packet. Evaluate what is knowable at that time; a later hostname cannot retroactively select that route. No address learning in M3F.2.
- Manage local `tg-ws-proxy-go`, config/secrets, procd supervision, LAN bind, link generation and upstream status.
- Document one-time client configuration and test message/file paths. Document voice-call limitations.
- Optional later integration of VPN/WireGuard/AmneziaWG/sing-box and destination-based routing; do not merge until existing OpenWrt21 support is validated.

Acceptance: Telegram proxy can restart independently from zapret; secrets are redacted; disabling it does not affect default routing or YouTube; no WAN-exposed admin endpoints.

## Longer-term (not in scope of first production release)

- User-configurable transport providers influenced by Tor PT architecture.
- Real Discord web/voice measurements, reusable domain/IP catalogs, transport fallback per service.
- Optional NAS metrics sync and a hosted probe fleet.
- OpenWrt 24+/nftables backend, tested independently rather than replacing the existing `iptables-legacy` platform adapter.

## Operational safety tests to maintain

| Failure injection | Expected result |
|---|---|
| Controller crashes | Normal routing unchanged; procd restarts controller |
| UI becomes unreachable | No firewall modification; CLI/SSH recovery |
| `nfqws2` exits | Correctly displayed failure; no wild auto-upgrade |
| Wrong strategy | Scope-limited experiment; rollback to last-known-good |
| SSH disconnects | Reversion still fires through supervised daemon |
| Reboot during pending update | Pending transaction recovered/rolled back before new apply |
| Engine version mismatches Lua | Staging rejected |
| General ISP outage | No endless strategy mutations |
| Telegram proxy crashes | Telegram service isolated; home LAN continues |
| Hostlist download invalid | Existing list retained |
| Offloading bypasses NFQUEUE | Warning and unsupported measurement state, not fake success |

## Suggested development order / first sessions

1. Generate `README`, architecture, roadmap and contributor rules; commit.
2. Implement `platform/inspect` (read-only) using fixture files and tests.
3. Implement `EngineAdapter.Inspect()` for the current `nfqws2` without stopping it.
4. Expose read-only `/api/v1/status` and dashboard from the controller.
5. Build event ring-buffer and incident type model.
6. Run locally in WSL mock mode; an isolated OpenWrt lab is a future milestone. Do **not** validate on Brume until separately approved.
