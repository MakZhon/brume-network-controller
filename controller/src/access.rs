use axum::{
    extract::Request,
    http::{Method, StatusCode, header},
};
pub(crate) fn authorize(host: &str, bearer: &str, req: &Request) -> Result<(), StatusCode> {
    let headers = req.headers();
    let exact = |name: header::HeaderName, value: &str| {
        let mut all = headers.get_all(name).iter();
        all.next().is_some_and(|h| h.as_bytes() == value.as_bytes()) && all.next().is_none()
    };
    if !exact(header::HOST, host) || req.uri().query().is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    if !exact(header::AUTHORIZATION, bearer) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if req.method() == Method::GET {
        return Ok(());
    }
    if req.method() != Method::POST || !exact(header::ORIGIN, &format!("http://{}", host)) {
        return Err(StatusCode::FORBIDDEN);
    }
    if !exact(header::CONTENT_TYPE, "application/json") {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    Ok(())
}
