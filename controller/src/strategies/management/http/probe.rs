use super::*;
use crate::probe::{MAX_BYTES, replay};
use axum::body::to_bytes;

fn reject(status: StatusCode, code: &'static str) -> Response {
    let message = match code {
        "unauthorized" => "Войдите заново.",
        "forbidden" => "Проверьте локальный адрес и отсутствие параметров запроса.",
        "content_type" => "Нужен тип application/json.",
        "body_limit" => "Размер журнала превышает 512 КиБ.",
        "timeout" => "Время чтения истекло. Повторите импорт.",
        "busy" => "Разбор занят. Повторите через несколько секунд.",
        "invalid_json" => "Выберите JSON-объект с журналом сеанса.",
        "invalid_schema" => {
            "Проверьте поля и повторяющиеся ключи. Выберите исходный журнал с flows, а не готовый отчёт с rows."
        }
        "demo_schema_1_only" => "Нужен учебный журнал schema 1, dataset demo.",
        "bad_window" => "Окно и ожидание должны быть от 1 до 120000 мс.",
        "bad_clients" => "Укажите от одного до четырёх разных IP клиентов.",
        "bad_endpoint" => "Проверьте IP клиента, семейство адресов и порты.",
        "bad_domain" => "Проверьте имя домена в ASCII.",
        "too_many_flows" => "Допустимо до 256 потоков.",
        "invalid_flow_id" => "Нужны уникальные положительные номера потоков.",
        "overlapping_flow" => {
            "Интервалы потоков с одинаковыми адресами, портами и транспортом пересекаются."
        }
        "goal_transport_conflict" => "Цель несовместима с транспортом.",
        "bad_event_count" => "Нужно от 1 до 128 событий на поток.",
        "invalid_event" => "Проверьте порядок и время событий, их тип и размер пакетов.",
        _ => "Не удалось завершить разбор.",
    };
    (status, Json(json!({"code":code,"message":message}))).into_response()
}

pub(super) async fn handle(State(s): State<Arc<Session>>, req: Request) -> Response {
    let response = match authorize(&s, &req) {
        Ok(()) => analyze(&s, req).await,
        Err(status) => reject(
            status,
            match status {
                StatusCode::UNAUTHORIZED => "unauthorized",
                StatusCode::UNSUPPORTED_MEDIA_TYPE => "content_type",
                _ => "forbidden",
            },
        ),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}

async fn analyze(s: &Session, req: Request) -> Response {
    let Ok(permit) = s.probe_slots.clone().try_acquire_owned() else {
        return reject(StatusCode::TOO_MANY_REQUESTS, "busy");
    };
    let bytes =
        match tokio::time::timeout(Duration::from_secs(3), to_bytes(req.into_body(), MAX_BYTES))
            .await
        {
            Err(_) => return reject(StatusCode::REQUEST_TIMEOUT, "timeout"),
            Ok(Err(_)) => return reject(StatusCode::PAYLOAD_TOO_LARGE, "body_limit"),
            Ok(Ok(bytes)) => bytes,
        };
    tokio::task::spawn_blocking(move || {
        // The worker owns the slot through serialization, even if the client leaves.
        let _permit = permit;
        match replay(&bytes) {
            Ok(report) => Json(report).into_response(),
            Err(code @ ("invalid_json" | "invalid_schema")) => {
                reject(StatusCode::BAD_REQUEST, code)
            }
            Err(code) => reject(StatusCode::UNPROCESSABLE_ENTITY, code),
        }
    })
    .await
    .unwrap_or_else(|_| reject(StatusCode::INTERNAL_SERVER_ERROR, "internal"))
}
