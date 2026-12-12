# OpenCode initial task — M0 + M1 (Rust, offline-only)

Ты — инженер проекта Brume Network Controller. Сначала прочитай `AGENTS.md`, `README.md`, `docs/ARCHITECTURE.md`, `docs/ROADMAP.md`, `docs/REFERENCES.md`. Если найдёшь противоречия, следуй приоритету: безопасность -> `AGENTS.md` -> текущие M0/M1 -> остальная документация.

**Контекст:** целевой GL.iNet Brume 3 работает в России и физически недоступен. Разработка идёт на WSL Ubuntu. На роутере уже используется `nfqws2` через очередь NFQUEUE 200, конфигурацией управляют старые скрипты. Связь удалённого администратора должна сохраняться.

**Запрет:** не используй SSH/SCP и удалённые запросы к Brume или LAN-устройствам; не изменяй `iptables`, nftables, роутинг и интерфейсы хоста/роутера; не выполняй инсталляций на Brume. Не запрашивай пароль от роутера. Любые сетевые запросы приложения в данном milestone — только к локальному HTTP API на `127.0.0.1`.

## Реализуй M0 + M1 целиком, не переходя к M2

1. **Rust backend:** один crate в `controller/`, Tokio + Axum + Serde + tracing + типизированные ошибки. Интерфейсы/traits `PlatformInspector`, `EngineInspector`, `CommandRunner`; внешние команды заменены mock в этом milestone. Предусмотри `mock`, будущий `linux-lab` и отключённый `openwrt` modes. Не включай реальное выполнение системных команд по умолчанию.
2. **Read-only API:** `GET /api/v1/status`, `/api/v1/engines`, `/api/v1/firewall`, `/api/v1/system`, `/healthz`. Определи версии DTO, стандартный формат ошибок, `source: mock`, timestamp, значения `unknown` для отсутствующих данных. Binding API по умолчанию только `127.0.0.1:8787`; fail-fast для попытки слушать внешний IP без отдельного production-auth механизма.
3. **Mock fixtures + tests:** набор реалистичных обезличенных снимков `ps`, `iptables`/`iptables-save`, `/proc/meminfo`, `/proc/stat`, versions, process absent/multiple, missing queue, parse error, unsupported backend. Парсеры отделены от выполнения команды. Обнаружение очереди 200 не трактовать как успех YouTube.
4. **UI:** Svelte + TypeScript + Vite. Dashboard со статусом платформы, `nfqws2`, NFQUEUE, процессами, RAM/CPU/uptime, версиями, источником данных и временны́ми метками; error/loading/unknown states; визуально выделять `MOCK`. UI обращается к локальному API; в UI нет действий записи.
5. **DX:** README с командами установки deps и локального запуска, `.gitignore`, Makefile с `dev`, `test`, `lint`, `build`. Команды `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `npm run build` должны пройти (если среды/зависимостей нет — сообщи точно). Не меняй глобальные сетевые настройки WSL.
6. **Cross-compile planning:** документируй целевую сборку `aarch64-unknown-linux-musl` и возможные нюансы OpenWrt, но не деплой и не тесты на реальном Brume.
7. **Learning notes:** добавь небольшое объяснение архитектурных выборов Rust (traits, ownership, async tasks, Arc если используется), а не генерируй необъяснимую сложную архитектуру.

## Последовательность работы

Сначала коротко перечисли план и файлы, которые собираешься создать. Затем реализуй минимальный end-to-end локальный вертикальный срез. Запусти тесты и сборки. В конце перечисли добавленные файлы, API, команды запуска, фактические результаты проверок и ограничения; укажи явно, что **реальный Brume никак не затронут**.

Не реализовывай self-healing, изменение firewall, Geneva, обновления, Telegram-proxy или запуск на настоящем роутере. Делай небольшие понятные изменения, не удаляй существующие документы.
