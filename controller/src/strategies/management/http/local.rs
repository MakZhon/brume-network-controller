use super::*;
use crate::strategies::management::library::{Error, Library, error, unavailable};
use tokio::sync::{Semaphore, mpsc, oneshot};

type Reply = Result<Vec<u8>, Error>;
struct Job {
    operation: String,
    body: bytes::Bytes,
    reply: oneshot::Sender<Reply>,
}
pub(super) struct Worker {
    send: mpsc::Sender<Job>,
    bodies: Semaphore,
}
impl Worker {
    pub(super) fn start() -> Self {
        let (send, mut queue) = mpsc::channel::<Job>(4);
        // A failed thread launch drops the receiver. M3C remains independent.
        let _ = std::thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                let mut current = None;
                while let Some(job) = queue.blocking_recv() {
                    let result = (|| {
                        if current.is_none() {
                            current = Some(Library::open(Path::new("local"))?)
                        }
                        current
                            .as_mut()
                            .ok_or_else(unavailable)?
                            .run(&job.operation, &job.body)
                    })();
                    let _ = job.reply.send(result);
                }
            });
        Self {
            send,
            bodies: Semaphore::new(6),
        }
    }
}
fn busy() -> Error {
    error(429, "busy", "Очередь библиотеки занята")
}

async fn run(s: &Session, req: Request) -> Reply {
    let operation = req
        .uri()
        .path()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned();
    let limit = match operation.as_str() {
        "state" | "methods" => 0,
        "validate" | "create" | "revise" => 256 * 1024,
        "catalog" => 640 * 1024,
        "assign" | "unassign" | "assess" | "list" | "history" | "get" | "delete" | "copy" => 2048,
        _ => return Err(error(404, "not_found", "Операция не найдена")),
    };
    if *req.method()
        != if limit == 0 {
            Method::GET
        } else {
            Method::POST
        }
    {
        return Err(error(405, "method", "Недопустимый метод"));
    }
    authorize(s, &req).map_err(|status| match status {
        StatusCode::UNAUTHORIZED => error(401, "unauthorized", "Требуется авторизация"),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => {
            error(415, "content_type", "Требуется application/json")
        }
        _ => error(403, "forbidden", "Проверьте адрес и источник запроса"),
    })?;
    let _slot = s.library.bodies.try_acquire().map_err(|_| busy())?;
    let body = tokio::time::timeout(
        Duration::from_secs(3),
        axum::body::to_bytes(req.into_body(), limit),
    )
    .await
    .map_err(|_| error(408, "timeout", "Истекло время чтения запроса"))?
    .map_err(|_| error(413, "body_limit", "Превышен размер запроса"))?;
    let (reply, rx) = oneshot::channel();
    s.library
        .send
        .try_send(Job {
            operation,
            body,
            reply,
        })
        .map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => busy(),
            mpsc::error::TrySendError::Closed(_) => unavailable(),
        })?;
    rx.await.map_err(|_| unavailable())?
}

pub(super) async fn handle(State(s): State<Arc<Session>>, req: Request) -> Response {
    let response = match run(&s, req).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "application/json")], bytes).into_response(),
        Err(Error(status, body)) => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(body),
        )
            .into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}
