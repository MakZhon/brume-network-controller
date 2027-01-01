# Brume Network Controller (BNC)

**[Probe Live · наблюдение по IP](docs/PROBE_LIVE.md)** — отдельный режим Linux
`probe-live` с одноимённой возможностью сборки. Учебный стенд показывает путь
от «Начать» до сравнения ТВ и ПК на синтетических пакетах. После потери
ответа на сохранение или отказ вкладка повторяет решение. Сокращённая
лента показывает и достигнутую цель, и последующий сброс. Обычная сборка
`make brume` не включает сервер Live. Реальный сбор и проверка на устройстве
не проводились и требуют отдельного разрешения.

**[Зондирование по IP](docs/PROBE_REPLAY.md)** — в `make manage` после входа выберите
«Зондирование» → «Открыть пример» → «Главная». Разбор и сравнение учебных журналов
выполняются локально. Сбор трафика выключен.

**[M3F.7c · Конструктор стратегий](docs/M3F7C.md)** — откройте библиотеку
в локальном режиме `make manage` в WSL. Правило хранит выбранную версию.
Сохранение новой версии не меняет назначение или трафик Brume.

**[M3F.7b · Локальная библиотека стратегий](docs/M3F7B.md)** — авторизованный
HTTP API `manage-local` в WSL/Linux glibc. Версии и выбор правила сохраняются
в `local/m3f7/library.sqlite3`. [Демонстрация](docs/examples/m3f7b/test_library.py)
создаёт свой временный стенд и проверяет перезапуск без обращения к Brume.

**[M3F.5 · Изоляция правил и ручная приёмка](docs/M3F.md)** — десять запросов
до и после замены стратегии Video TCP, проверка отмены и чек-лист M3F Demo.

**[M3F.4 · Редактор сервисов и стратегий](docs/M3F.md)** — в WSL выполните
`make manage`, во втором терминале `cat local/m3c/token`. Откройте
http://127.0.0.1:8787/ → «Войти» → «Редактор сервисов». Введите токен только
на своём стенде. Черновик исчезнет при перезагрузке. Применения на устройстве нет.

**[M3F.3 · Локальный план](docs/M3F.md)** — объяснение выбора, ограничения проекции
zapret2/nfqws2 и сравнение двух каталогов без применения.

**[M3F.2 · Локальный симулятор фильтров](docs/M3F.md)** — выбор по домену, IPv4/IPv6,
CIDR и транспорту. Примеры YouTube Video и Discord Voice работают без сети.

**[M3F.1 · Сервисы и привязки](docs/M3F.md)** — локальный просмотр четырёх примеров без запуска движка.

**[M3E · Сравнение проб с Brume](docs/M3E.md)** — обычный и помеченный OUTPUT
на одном IPv4 для TCP и HTTP/3. По умолчанию выключено. Клиентский FORWARD остаётся внешним.

**[M3D · Обзор OpenWrt](docs/M3D.md)** — устройство, внешний nfqws2, очередь 200,
опциональные проверки страниц с Brume и ручные отметки в браузере.

**M3C · Локальный стенд · Brume не изменяется.** В WSL запустите `make manage`,
откройте **http://127.0.0.1:8787/** → «Стратегии → Управление». Во втором терминале
из корня проекта прочитайте `cat local/m3c/token` и введите токен на странице.
Не публикуйте его. На чистом стенде сравните `demo-v1` и `demo-v2`. Смена
записывается в `local/m3c/`, через 60 секунд без подтверждения отдельный процесс
возвращает базу. Движок имитируется, проверок сайтов нет.
[Демонстрация, ограничения и восстановление](docs/M3C.md).

**M3B — `make internet` → http://127.0.0.1:8787/**. На вкладке «Стратегии» выберите
«Было» и «Стало» → «Испытания». Для сравнения сохранённых ревизий положите готовый
журнал `trials.json` рядом с `.args` в `local/strategies/` до старта. Видны результаты
в одинаковых условиях, причины исключений и экспорт видимых строк в JSON.
[Формат, пример без перезаписи своих файлов и ограничения](docs/M3B.md).

**M3A**. На вкладке «Интернет» —
проверки страниц из WSL и кнопка «История» у каждого сайта (до 30 замеров за запуск).
На вкладке «Стратегии» — просмотр и сравнение локальных копий `nfqws2`.
Положите свои `<id>.args` в `local/strategies/` до старта. Каталог необязателен.
[Запуск, отметки по SHA-256 и ограничения M3A](docs/M3A.md).

**M2D.4**. В [`examples/internet.json`](examples/internet.json) задаются `sites`,
`interval_s` и `ui_polls_per_minute` (0 — вручную). По умолчанию раз в минуту
проверяются страницы Google, YouTube и Discord. [DNS, TCP и HTTP/3](docs/M2D_4.md).

**M2D.3 — `make lab` → http://127.0.0.1:8787/**. Реальный файл на Loopback:
HTTP/3, таймаут, резервная загрузка по HTTP/2 и восстановление за ~32 с.
`make dev` — прежние сценарии MOCK. `make brume` — отдельная ARM64-сборка со встроенным UI.
[Запуск, профиль и ручная проверка OpenWrt](docs/M2D_3.md). Для сборки и стенда роутер не нужен.

A small, self-hosted control plane for the GL.iNet Brume 3 (GL-MT5000), starting with the existing zapret2 installation. Future milestones are described in [the roadmap](docs/ROADMAP.md).

## Запуск в WSL Ubuntu

Нужны `make`, системный C-линкер (`build-essential`), Rust stable с `rustfmt` и `clippy`,
Node.js 22.13+ (ветка 22 LTS) с npm. Проверено на Ubuntu 24.04, Rust 1.100.1, Node 22.24.0.
Если инструментов ещё нет, установите [rustup](https://rustup.rs/) и [Node.js для Linux](https://nodejs.org/en/download)
внутри WSL. В текущей среде инструменты уже есть в `~/.cargo/bin` и `~/.local/node22/bin`;
Makefile ищет и в этих каталогах. Из корня репозитория:

```bash
export PATH="$HOME/.cargo/bin:$HOME/.local/node22/bin:$PATH"
rustup component add rustfmt clippy
cargo fetch --locked --manifest-path controller/Cargo.toml
npm --prefix web ci --no-audit --no-fund
make internet
```

Для установки зависимостей нужен доступ к реестрам пакетов. **После установки** достаточно `make internet`
для реальных сайтов из WSL или `make lab` для локального стенда.
Откройте **http://127.0.0.1:8787/**. Vite собирает статику, Rust встраивает её в исполняемый файл
с feature `dashboard`. Сервис отдаёт UI и API с одного адреса, без CDN и Node.js во время работы.
Остановка — `Ctrl+C`. После правок UI повторите команду запуска.

### Демонстрация MOCK (`make dev`)

В меню **MOCK** выберите сценарий, например «Процесс остановлен». Это параметр одного GET-запроса:
правила могут остаться видимыми при отсутствии процесса. «Обновить» повторно читает тот же снимок.
Время в интерфейсе — время чтения. «Система» показывает процессы, версии, хеши и детали платформы;
«Журнал» — последние 32 чтения статуса в памяти текущего процесса.

Для разработки с горячей перезагрузкой вместо `make dev` запустите в двух терминалах:

```bash
# Терминал 1: только API
cargo run --locked --manifest-path controller/Cargo.toml
# Терминал 2: http://127.0.0.1:5173/ с проксированием /api/ на 127.0.0.1:8787
npm --prefix web run dev
```

`BNC_MODE` принимает `mock` (по умолчанию), `internet`, `lab` (с feature `lab`), `manage-local` и `openwrt`.
Во всех режимах допустим только `BNC_LISTEN=127.0.0.1:<порт>` (по умолчанию `8787`).
Для отдельного Vite используйте стандартный порт API. `examples/config.example.yaml` — эскиз, YAML не загружается.

### M2B: фоновый сборщик

При `make dev` и запуске release сборщик стартует вместе с HTTP-сервером. Первый
снимок создаётся сразу, затем каждые 30 секунд. Сценарий выбирается **при старте**:

```bash
BNC_SCENARIO=demo make dev
```

Варианты: `demo` (по умолчанию), `quic_only`, `network_only`, `revision_change`,
`retention`, `multi_service`. Все последовательности конечны. Через 90 секунд после последнего
замера наблюдавшийся поток становится `stale`. Меню MOCK в Dashboard выбирает только
fixtures M1. Снимки M2B доступны через GET:

```bash
curl --noproxy '*' http://127.0.0.1:8787/api/v1/checks
curl --noproxy '*' http://127.0.0.1:8787/api/v1/health
curl --noproxy '*' http://127.0.0.1:8787/api/v1/incidents
curl --noproxy '*' 'http://127.0.0.1:8787/api/v1/metrics?window=1h'
curl --noproxy '*' 'http://127.0.0.1:8787/api/v1/metrics?window=24h'
```

Как читать `(run_id, snapshot_id)`, интервалы, пропуски и причины переходов:
[docs/M2B_RUST.md](docs/M2B_RUST.md). О модели без таймеров: [docs/M2A_RUST.md](docs/M2A_RUST.md).

### M2B.1: независимые проверки YouTube и Discord

Для запуска только API из корня проекта:

```bash
BNC_SCENARIO=multi_service cargo run --locked --manifest-path controller/Cargo.toml
```

В `multi_service` один клиент за девять циклов даёт два независимых инцидента.
На 60-й секунде открывается `discord.voice_media`. На 150-й он закрывается и в том
же снимке открывается `video_quic`. На 240-й видео восстанавливается, на 330-й
поток устаревает. Три остальных потока остаются без измерений.

`GET /api/v1/checks` описывает 12 рядов этого сценария или 7 рядов прежних сценариев.
Для сопоставления используйте `series`, для группировки — `service_id` и `check_id`.
У сети `service_id: null`. В каждом потоке одна общая пара контрольных измерений.
Успешная сигнализация Discord не подтверждает передачу звука, а проверка с роутера
не подтверждает работу видео или голоса у клиента. [Каталог, примеры и добавление сервиса](docs/M2B_1_RUST.md).

### M2C: «Доступность» в Dashboard

После установки зависимостей из корня проекта:

```bash
BNC_SCENARIO=multi_service make dev
```

Для запуска уже собранного варианта:

```bash
make build
BNC_SCENARIO=multi_service ./controller/target/release/brume-controller
```

Откройте **http://127.0.0.1:8787/** → **Доступность** → **Проверки**.
Выберите «Клиент A · IPv4 · FORWARD». На `01:00` в Discord виден сбой голоса,
на `02:30` в YouTube — сбой видео HTTP/3 при работающей странице. В этот момент
в истории уже есть восстановление голоса. Время считается от старта сборщика.

«Устройства» показывает все потоки, «Инциденты» — события выбранного потока.
«Обновить» читает снимок сразу; пока раздел виден, Dashboard обновляет его и
автоматически. Сценарий задаётся при запуске. Меню MOCK в других разделах
управляет только снимками M1. [Как читать матрицу, график и историю](docs/M2C.md).

### Проверки и сборка

```bash
make lint   # cargo fmt --check, cargo clippy --all-targets -- -D warnings, svelte-check
RUST_TEST_THREADS=1 make test   # cargo test (включая 60 с возврата M3C) и тесты Node
make build  # npm run build + release со встроенным UI для текущей WSL
./controller/target/release/brume-controller
```

`cargo` можно вызывать отдельно из `controller/`, а `npm run build` — из `web/`.
При сборке Rust без `dashboard` каталог `web/dist` не требуется; доступны только API и `/healthz`.

### API v1 — совместимость M1 в MOCK

| GET | Содержимое |
|---|---|
| `/healthz` | Жив ли HTTP-сервис; не проверяет доступность сети |
| `/api/v1/status` | Сводка `system`, `engines`, `firewall`, `playback`, `history` |
| `/api/v1/system` | Платформа, интерфейсы, CPU, RAM, uptime |
| `/api/v1/engines` | Массив: `nfqws2`, версии, процессы и владение |
| `/api/v1/firewall` | Backend, наличие правил для очереди 200 в `FORWARD`, счётчики |

```bash
curl --noproxy '*' http://127.0.0.1:8787/healthz
curl --noproxy '*' 'http://127.0.0.1:8787/api/v1/status?scenario=stopped'
curl --noproxy '*' 'http://127.0.0.1:8787/api/v1/firewall?scenario=unsupported'
```

У четырёх маршрутов `/api/v1/` из таблицы M1 есть необязательный `scenario`: `running` (по умолчанию), `stopped`,
`multiple`, `no_queue`, `missing_commands`, `malformed`, `unsupported`. Контракт ответов,
формат fixtures, границы достоверности, пояснения Rust и план сборки ARM64 — в [docs/MOCK.md](docs/MOCK.md).

## Current development policy (December 2026)

- **Default mode: `mock` and loopback-only API (`127.0.0.1:8787`).**
- `linux-lab` mode is reserved for explicitly isolated Linux test environments.
- `openwrt` is opt-in and read-only. Network measurements require explicit `BNC_PROFILE` (file) or `BNC_SITES` (pages).
- No SSH, SCP, remote network probes, firewall edits, daemon restarts, or package installation on the production Brume.
- Hardware validation of the ARM64 build is pending owner action.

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

`controller/` contains the Rust service, tests and embedded fixtures; `web/` contains the Svelte dashboard.
`docs/` covers the mock implementation and future architecture. Packaging and production integration are deferred.
