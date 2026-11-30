//! Authenticated loopback HTTP/1 API. No desktop, remote routing or file paths.
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::json;
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;
use voice_core::{
    cancel::CancelToken,
    engine::{ENGINE_THREAD_STACK_BYTES, EngineInfo},
    provider::SttProvider,
    scheduler::{Limits, Scheduler},
};

pub const MODEL_ID: &str = voice_core::engine::DEFAULT_MODEL_ID;
const MAX_BODY: usize = 25 * 1024 * 1024;
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct ApiToken(Arc<str>);
impl ApiToken {
    pub fn new(value: String) -> Result<Self, String> {
        if !(32..=128).contains(&value.len())
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("API token must be 32–128 URL-safe ASCII bytes".into());
        }
        Ok(Self(value.into()))
    }
    #[cfg(any(feature = "transcribe", feature = "lan"))]
    pub fn from_env(name: &str) -> Result<Self, String> {
        Self::new(
            std::env::var(name)
                .map_err(|_| format!("set {name} before using this network mode"))?,
        )
    }
    #[cfg(feature = "lan")]
    pub fn authorization(&self) -> axum::http::HeaderValue {
        let mut header: axum::http::HeaderValue = format!("Bearer {}", self.0)
            .parse()
            .expect("validated ASCII token");
        header.set_sensitive(true);
        header
    }
    fn matches(&self, supplied: &str) -> bool {
        // Compare all bytes for fixed-length credentials; never log either key.
        if supplied.len() != self.0.len() {
            return false;
        }
        bool::from(self.0.as_bytes().ct_eq(supplied.as_bytes()))
    }
}

struct ApiError {
    status: StatusCode,
    message: &'static str,
    code: &'static str,
    param: Option<String>,
}
impl ApiError {
    fn new(
        status: StatusCode,
        message: &'static str,
        code: &'static str,
        param: Option<&str>,
    ) -> Self {
        Self {
            status,
            message,
            code,
            param: param.map(str::to_owned),
        }
    }
    fn bad(message: &'static str, param: &str) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            message,
            "invalid_parameter",
            Some(param),
        )
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let kind = match self.status {
            StatusCode::UNAUTHORIZED => "authentication_error",
            StatusCode::TOO_MANY_REQUESTS => "rate_limit_error",
            s if s.is_server_error() => "server_error",
            _ => "invalid_request_error",
        };
        let mut response = (self.status, Json(json!({"error":{"message":self.message,"type":kind,"param":self.param,"code":self.code}}))).into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert("www-authenticate", "Bearer".parse().unwrap());
        }
        if self.status == StatusCode::TOO_MANY_REQUESTS {
            response
                .headers_mut()
                .insert("retry-after", "1".parse().unwrap());
        }
        response
            .headers_mut()
            .insert("cache-control", "no-store".parse().unwrap());
        response
    }
}

trait Backend: Send + Sync {
    fn transcribe(&self, bytes: &[u8], cancel: &CancelToken) -> Result<String, ApiError>;
}
struct ModelBackend<P> {
    scheduler: Scheduler<P>,
    failed: Arc<AtomicBool>,
}
impl<P: SttProvider + Send> Backend for ModelBackend<P> {
    fn transcribe(&self, bytes: &[u8], cancel: &CancelToken) -> Result<String, ApiError> {
        if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(ApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Only RIFF/WAV audio is supported.",
                "unsupported_codec",
                Some("file"),
            ));
        }
        let pcm = crate::wav::decode(bytes, Limits::default())
            .map_err(|_| ApiError::bad("Invalid, unsupported or oversized WAV audio.", "file"))?;
        self.scheduler.transcribe(&pcm, cancel).map_err(|_| {
            if cancel.is_cancelled() {
                ApiError::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    "Inference cancelled or deadline exceeded; request was not replayed.",
                    "inference_timeout",
                    None,
                )
            } else {
                self.failed.store(true, Ordering::Release);
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Inference failed; restart the worker before retrying.",
                    "inference_error",
                    None,
                )
            }
        })
    }
}

#[derive(Clone)]
struct App {
    backend: Arc<dyn Backend>,
    info: EngineInfo,
    gate: Arc<Semaphore>,
    failed: Arc<AtomicBool>,
    token: ApiToken,
    port: u16,
    tls_authority: Option<String>,
}

fn app<P: SttProvider + Send + 'static>(
    scheduler: Scheduler<P>,
    info: EngineInfo,
    token: ApiToken,
    port: u16,
) -> App {
    let failed = Arc::new(AtomicBool::new(false));
    App {
        backend: Arc::new(ModelBackend {
            scheduler,
            failed: failed.clone(),
        }),
        info,
        failed,
        token,
        port,
        tls_authority: None,
        gate: Arc::new(Semaphore::new(1)),
    }
}

fn router(app: App) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/audio/transcriptions", post(transcribe))
        .fallback(|| async {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "Unknown endpoint.",
                "not_found",
                None,
            )
        })
        .method_not_allowed_fallback(|| async {
            ApiError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "Method not allowed.",
                "method_not_allowed",
                None,
            )
        })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(app.clone(), authenticate))
        .with_state(app)
}

fn authorized(headers: &HeaderMap, app: &App) -> bool {
    let mut values = headers.get_all("authorization").iter();
    let Some(value) = values.next().and_then(|v| v.to_str().ok()) else {
        return false;
    };
    values.next().is_none()
        && value.split_once(' ').is_some_and(|(scheme, value)| {
            scheme.eq_ignore_ascii_case("Bearer") && app.token.matches(value)
        })
}

fn local_authority(value: &str, port: u16) -> bool {
    value.eq_ignore_ascii_case(&format!("localhost:{port}"))
        || value
            .parse::<SocketAddr>()
            .is_ok_and(|address| address.ip().is_loopback() && address.port() == port)
}

async fn authenticate(State(app): State<App>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    if !authorized(headers, &app) {
        return ApiError::new(
            StatusCode::UNAUTHORIZED,
            "A valid bearer API key is required.",
            "invalid_api_key",
            None,
        )
        .into_response();
    }
    let hosts: Vec<_> = headers.get_all("host").iter().collect();
    let origins: Vec<_> = headers.get_all("origin").iter().collect();
    let host_ok = hosts.len() == 1
        && hosts[0].to_str().is_ok_and(|v| match &app.tls_authority {
            Some(expected) => v == expected,
            None => local_authority(v, app.port),
        });
    let origin_ok = origins.is_empty()
        || (app.tls_authority.is_none()
            && origins.len() == 1
            && origins[0]
                .to_str()
                .ok()
                .and_then(|v| v.strip_prefix("http://"))
                .is_some_and(|v| local_authority(v, app.port)));
    if !host_ok || !origin_ok || request.uri().authority().is_some() {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "Host or Origin is not an allowed loopback authority.",
            "forbidden_origin",
            None,
        )
        .into_response();
    }
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    response
}

async fn health(State(app): State<App>) -> Response {
    let failed = app.failed.load(Ordering::Acquire);
    let busy = app.gate.available_permits() == 0;
    (if failed { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::OK }, Json(json!({
        "status":if failed {"unavailable"} else if busy {"busy"} else {"ready"},
        "model":MODEL_ID,"backend":app.info,"capabilities":{"batch":true,"streaming":false,"languages":["en"],"codecs":["wav"],"response_formats":["json","text"]},
        "limits":{"upload_bytes":MAX_BODY,"audio_seconds":120,"inference_seconds":180,"concurrent_transcriptions":1}
    }))).into_response()
}
async fn models() -> Json<serde_json::Value> {
    Json(
        json!({"object":"list","data":[{"id":MODEL_ID,"object":"model","created":0,"owned_by":"local"}]}),
    )
}

struct Upload {
    bytes: Vec<u8>,
    text: bool,
}
fn multipart_error(error: axum::extract::multipart::MultipartError) -> ApiError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Multipart body exceeds 25 MiB.",
            "request_too_large",
            Some("file"),
        )
    } else {
        ApiError::bad("Malformed multipart upload.", "file")
    }
}
async fn upload(request: Request, app: &App) -> Result<Upload, ApiError> {
    let mut multipart = Multipart::from_request(request, app).await.map_err(|_| {
        ApiError::bad(
            "Expected multipart/form-data with file and model fields.",
            "file",
        )
    })?;
    let mut file = None;
    let mut model = None;
    let mut format = None;
    let mut seen = std::collections::HashSet::new();
    while let Some(mut field) = multipart.next_field().await.map_err(multipart_error)? {
        let name = field
            .name()
            .filter(|name| !name.is_empty() && name.len() <= 32)
            .ok_or_else(|| ApiError::bad("Multipart field names must be 1–32 bytes.", "file"))?
            .to_string();
        if !seen.insert(name.clone()) {
            return Err(ApiError::bad("Duplicate multipart field.", &name));
        }
        if seen.len() > 8 {
            return Err(ApiError::bad("Too many multipart fields.", "file"));
        }
        if name == "file" {
            // Neither filename nor MIME type determines the decoder or a disk path.
            let mut bytes = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                if bytes.len().saturating_add(chunk.len()) > MAX_BODY {
                    return Err(ApiError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "Audio upload exceeds 25 MiB.",
                        "request_too_large",
                        Some("file"),
                    ));
                }
                bytes.extend_from_slice(&chunk);
            }
            if bytes.is_empty() {
                return Err(ApiError::bad("Audio file is empty.", "file"));
            }
            file = Some(bytes);
            continue;
        }
        if !matches!(
            name.as_str(),
            "model" | "language" | "response_format" | "temperature" | "prompt" | "stream"
        ) {
            return Err(ApiError::bad("Unsupported transcription parameter.", &name));
        }
        let mut value = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
            if value.len().saturating_add(chunk.len()) > 1024 {
                return Err(ApiError::bad("Parameter exceeds 1024 bytes.", &name));
            }
            value.extend_from_slice(&chunk);
        }
        let value = std::str::from_utf8(&value)
            .map_err(|_| ApiError::bad("Parameters must be UTF-8.", &name))?;
        match name.as_str() {
            "model" => model = Some(value.to_string()),
            "response_format" => format = Some(value.to_string()),
            "language" if value == "en" => {}
            "temperature" if value.parse::<f64>().ok() == Some(0.0) => {}
            "prompt" if value.is_empty() => {}
            "stream" if value == "false" => {}
            "language" => {
                return Err(ApiError::bad(
                    "This model supports only language=en.",
                    "language",
                ));
            }
            "temperature" => {
                return Err(ApiError::bad(
                    "Only temperature=0 is supported.",
                    "temperature",
                ));
            }
            "prompt" => {
                return Err(ApiError::bad(
                    "Prompt conditioning is unsupported.",
                    "prompt",
                ));
            }
            "stream" => {
                return Err(ApiError::bad(
                    "REST streaming is unsupported; the desktop WebSocket extension is unchanged.",
                    "stream",
                ));
            }
            _ => unreachable!(),
        }
    }
    let model = model.ok_or_else(|| ApiError::bad("model is required.", "model"))?;
    if model != MODEL_ID {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "Requested model is not loaded.",
            "model_not_found",
            Some("model"),
        ));
    }
    let text = match format.as_deref().unwrap_or("json") {
        "json" => false,
        "text" => true,
        _ => {
            return Err(ApiError::bad(
                "Supported response formats are json and text; timestamps are not available.",
                "response_format",
            ));
        }
    };
    Ok(Upload {
        bytes: file.ok_or_else(|| ApiError::bad("file is required.", "file"))?,
        text,
    })
}

struct CancelOnDrop(CancelToken);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

async fn transcribe(State(app): State<App>, request: Request) -> Result<Response, ApiError> {
    if app.failed.load(Ordering::Acquire) {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Model unavailable; restart required.",
            "model_unavailable",
            None,
        ));
    }
    let permit = app.gate.clone().try_acquire_owned().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Model busy; request was not queued.",
            "model_busy",
            None,
        )
    })?;
    let upload = tokio::time::timeout(UPLOAD_TIMEOUT, upload(request, &app))
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::REQUEST_TIMEOUT,
                "Upload deadline exceeded.",
                "upload_timeout",
                None,
            )
        })??;
    let cancel = CancelToken::new();
    let _guard = CancelOnDrop(cancel.clone());
    let backend = app.backend.clone();
    let failed = app.failed.clone();
    let worker = tokio::task::spawn_blocking(move || {
        // Retain admission until native work exits, even if the HTTP client leaves.
        let _permit = permit;
        backend.transcribe(&upload.bytes, &cancel)
    });
    let result = tokio::time::timeout(Duration::from_secs(185), worker)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::GATEWAY_TIMEOUT,
                "Inference deadline exceeded; request was not replayed.",
                "inference_timeout",
                None,
            )
        })?
        .map_err(|_| {
            failed.store(true, Ordering::Release);
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Inference worker failed; restart required.",
                "inference_error",
                None,
            )
        })??;
    Ok(if upload.text {
        ([("content-type", "text/plain; charset=utf-8")], result).into_response()
    } else {
        Json(json!({"text":result})).into_response()
    })
}

pub fn run<P: SttProvider + Send + 'static>(
    address: SocketAddr,
    token: ApiToken,
    scheduler: Scheduler<P>,
    info: EngineInfo,
) -> Result<(), String> {
    if !address.ip().is_loopback() {
        return Err("HTTP may bind only to loopback".into());
    }
    run_server(address, token, scheduler, info, Transport::Loopback)
}

#[derive(Clone)]
enum Transport {
    Loopback,
    #[cfg(feature = "lan")]
    Tls(tokio_rustls::TlsAcceptor),
}

#[cfg(feature = "lan")]
pub fn run_lan<P: SttProvider + Send + 'static>(
    address: SocketAddr,
    token: ApiToken,
    scheduler: Scheduler<P>,
    info: EngineInfo,
    tls: tokio_rustls::TlsAcceptor,
) -> Result<(), String> {
    if !crate::lan::private_address(address.ip()) {
        return Err("LAN requires an explicit private/loopback unicast address; wildcards/public addresses are refused".into());
    }
    run_server(address, token, scheduler, info, Transport::Tls(tls))
}

pub(crate) async fn connection<
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
>(
    stream: T,
    router: Router,
) {
    let service = hyper_util::service::TowerToHyperService::new(router);
    let mut http = hyper::server::conn::http1::Builder::new();
    http.keep_alive(false)
        .max_buf_size(16 * 1024)
        .max_headers(32)
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(Duration::from_secs(5));
    let _ = http
        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
        .await;
}

fn run_server<P: SttProvider + Send + 'static>(
    address: SocketAddr,
    token: ApiToken,
    scheduler: Scheduler<P>,
    info: EngineInfo,
    transport: Transport,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(2)
        .thread_stack_size(ENGINE_THREAD_STACK_BYTES)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let result = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(address).await.map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        #[allow(unused_mut)] // TLS authority is set only in optional LAN builds.
        let mut state = app(scheduler, info, token, address.port());
        let scheme = match &transport {
            Transport::Loopback => "http",
            #[cfg(feature = "lan")]
            Transport::Tls(_) => { state.tls_authority = Some(address.to_string()); "https" },
        };
        let router = router(state);
        eprintln!("voiced: authenticated HTTP listening on {scheme}://{address}");
        let connections = Arc::new(Semaphore::new(8));
        let mut tasks = tokio::task::JoinSet::new();
        let shutdown = tokio::signal::ctrl_c();
        tokio::pin!(shutdown);
        loop {
            // Bound retained task handles as well as open sockets; do not rely
            // on select fairness to reap a burst of completed connections.
            while tasks.try_join_next().is_some() {}
            tokio::select! {
                signal = &mut shutdown => { signal.map_err(|error| error.to_string())?; break; },
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
                incoming = listener.accept() => {
                    let (stream, peer) = incoming.map_err(|e| e.to_string())?;
                    match &transport {
                        Transport::Loopback if !peer.ip().is_loopback() => continue,
                        #[cfg(feature = "lan")]
                        Transport::Tls(_) if !crate::lan::private_address(peer.ip()) => continue,
                        _ => {},
                    }
                    while tasks.try_join_next().is_some() {}
                    // Completed tasks may release their socket permit just
                    // before publishing their join result on another thread.
                    // Do not count that transient handle as an open socket.
                    if tasks.len() >= 16 { continue; }
                    let Ok(permit) = connections.clone().try_acquire_owned() else { continue; };
                    let router = router.clone();
                    let transport = transport.clone();
                    tasks.spawn(async move {
                        let _permit = permit;
                        let work = async move { match transport {
                            Transport::Loopback => connection(stream, router).await,
                            #[cfg(feature = "lan")]
                            Transport::Tls(acceptor) => {
                                if let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(5), acceptor.accept(stream)).await {
                                    connection(stream, router).await;
                                }
                            }
                        }};
                        let _ = tokio::time::timeout(Duration::from_secs(220), work).await;
                    });
                }
            }
        }
        tasks.shutdown().await;
        Ok(())
    });
    runtime.shutdown_timeout(Duration::from_secs(5));
    result
}

#[cfg(all(test, feature = "lan"))]
pub(crate) fn test_lan_router(
    address: SocketAddr,
) -> (Router, Arc<std::sync::atomic::AtomicUsize>) {
    let (mut state, calls) = tests::fixture(None, false);
    state.port = address.port();
    state.tls_authority = Some(address.to_string());
    (router(state), calls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use std::sync::atomic::AtomicUsize;
    use tower::ServiceExt;
    use voice_core::{
        engine::{StreamHooks, StreamOutcome, StreamPreset},
        provider::Capabilities,
    };
    const KEY: &str = "fixture-key-not-a-real-secret-123456";
    struct Fake {
        calls: Arc<AtomicUsize>,
        wait: Option<tokio::sync::mpsc::UnboundedSender<CancelToken>>,
        fail: bool,
    }
    impl SttProvider for Fake {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                batch: true,
                streaming: false,
                cancellation: true,
                sample_rate_hz: 16000,
                channels: 1,
            }
        }
        fn info(&self) -> EngineInfo {
            EngineInfo {
                backend: "fixture".into(),
                device: "test".into(),
            }
        }
        fn transcribe(&mut self, _: &[f32], cancel: &CancelToken) -> Result<String, String> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if let Some(wait) = &self.wait {
                wait.send(cancel.clone()).unwrap();
                while !cancel.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                return Err("cancelled".into());
            }
            if self.fail {
                return Err("private native error/path must not leave the server".into());
            }
            Ok("fixture transcript".into())
        }
        fn stream(
            &mut self,
            _: &mut dyn StreamHooks,
            _: StreamPreset,
            _: &CancelToken,
        ) -> Result<StreamOutcome, String> {
            Err("unsupported".into())
        }
    }
    pub(super) fn fixture(
        wait: Option<tokio::sync::mpsc::UnboundedSender<CancelToken>>,
        fail: bool,
    ) -> (App, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let fake = Fake {
            calls: calls.clone(),
            wait,
            fail,
        };
        let info = fake.info();
        (
            app(
                Scheduler::new(fake, Limits::default()).unwrap(),
                info,
                ApiToken::new(KEY.into()).unwrap(),
                14322,
            ),
            calls,
        )
    }
    fn request(method: &str, path: &str) -> axum::http::request::Builder {
        Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1:14322")
            .header("authorization", format!("Bearer {KEY}"))
    }
    fn wav() -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(
            &mut cursor,
            hound::WavSpec {
                channels: 1,
                sample_rate: 16000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..256 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        cursor.into_inner()
    }
    fn multipart(params: &[(&str, &str)], bytes: &[u8]) -> Request {
        let mut body = Vec::new();
        for (name, value) in params {
            body.extend_from_slice(format!("--fixture\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
        }
        body.extend_from_slice(b"--fixture\r\nContent-Disposition: form-data; name=\"file\"; filename=\"../../ignored.wav\"\r\nContent-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n--fixture--\r\n");
        request("POST", "/v1/audio/transcriptions")
            .header("content-type", "multipart/form-data; boundary=fixture")
            .body(Body::from(body))
            .unwrap()
    }
    async fn json_response(response: Response) -> serde_json::Value {
        serde_json::from_slice(&to_bytes(response.into_body(), MAX_BODY).await.unwrap()).unwrap()
    }
    #[test]
    fn credentials_and_bind_are_strict() {
        for key in [
            "short".to_string(),
            " ".repeat(32),
            "x".repeat(129),
            "é".repeat(32),
        ] {
            assert!(ApiToken::new(key).is_err());
        }
        let key = ApiToken::new(KEY.into()).unwrap();
        assert!(key.matches(KEY));
        assert!(!key.matches(&"x".repeat(KEY.len())));
        let (state, _) = fixture(None, false);
        assert!(!local_authority("evil.test:14322", 14322));
        assert!(!local_authority("localhost:14321", 14322));
        let fake = Fake {
            calls: Arc::new(AtomicUsize::new(0)),
            wait: None,
            fail: false,
        };
        assert!(
            run(
                "0.0.0.0:14322".parse().unwrap(),
                key,
                Scheduler::new(fake, Limits::default()).unwrap(),
                state.info
            )
            .is_err()
        );
    }
    #[tokio::test]
    async fn auth_and_browser_guards_apply_to_every_route() {
        let (state, calls) = fixture(None, false);
        let router = router(state);
        for path in [
            "/health",
            "/v1/models",
            "/v1/audio/transcriptions",
            "/unknown",
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .header("host", "127.0.0.1:14322")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()["www-authenticate"], "Bearer");
        }
        for (name, value) in [
            ("host", "evil.test:14322"),
            ("origin", "https://evil.test"),
            ("origin", "null"),
            ("origin", "http://localhost:9999"),
        ] {
            let mut req = request("GET", "/health").body(Body::empty()).unwrap();
            req.headers_mut().insert(name, value.parse().unwrap());
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
        let mut req = request("GET", "/health").body(Body::empty()).unwrap();
        req.headers_mut()
            .insert("authorization", format!("bearer {KEY}").parse().unwrap());
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::OK
        );
        let mut req = request("GET", "/health").body(Body::empty()).unwrap();
        req.headers_mut()
            .append("host", "localhost:14322".parse().unwrap());
        assert_eq!(
            router.clone().oneshot(req).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let mut req = request("GET", "/health").body(Body::empty()).unwrap();
        req.headers_mut()
            .append("authorization", format!("Bearer {KEY}").parse().unwrap());
        assert_eq!(
            router.oneshot(req).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
    #[tokio::test]
    async fn health_and_models_describe_only_loaded_capabilities() {
        let (state, _) = fixture(None, false);
        let router = router(state);
        let response = router
            .clone()
            .oneshot(request("GET", "/v1/models").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        let body = json_response(response).await;
        assert_eq!(body["data"][0]["id"], MODEL_ID);
        let body = json_response(
            router
                .oneshot(request("GET", "/health").body(Body::empty()).unwrap())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(body["status"], "ready");
        assert_eq!(body["capabilities"]["codecs"], json!(["wav"]));
        assert_eq!(body["capabilities"]["streaming"], false);
    }
    #[tokio::test]
    async fn valid_wav_json_and_text_use_same_provider() {
        let (state, calls) = fixture(None, false);
        let router = router(state);
        for format in ["json", "text"] {
            let response = router
                .clone()
                .oneshot(multipart(
                    &[
                        ("model", MODEL_ID),
                        ("response_format", format),
                        ("language", "en"),
                        ("temperature", "0"),
                    ],
                    &wav(),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            if format == "json" {
                assert_eq!(json_response(response).await["text"], "fixture transcript");
            } else {
                assert!(
                    response.headers()["content-type"]
                        .to_str()
                        .unwrap()
                        .starts_with("text/plain")
                );
                assert_eq!(
                    &to_bytes(response.into_body(), 1024).await.unwrap()[..],
                    b"fixture transcript"
                );
            }
        }
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
    #[tokio::test]
    async fn unsupported_parameters_never_reach_inference() {
        let (state, calls) = fixture(None, false);
        let router = router(state);
        for (key, value) in [
            ("language", "de"),
            ("response_format", "verbose_json"),
            ("stream", "true"),
            ("prompt", "condition"),
            ("temperature", "1"),
            ("unknown", "1"),
            ("model", MODEL_ID),
        ] {
            let response = router
                .clone()
                .oneshot(multipart(&[("model", MODEL_ID), (key, value)], &wav()))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{key}");
            assert!(json_response(response).await["error"]["message"].is_string());
        }
        let response = router
            .clone()
            .oneshot(multipart(&[("model", "whisper-1")], &wav()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            json_response(response).await["error"]["code"],
            "model_not_found"
        );
        assert_eq!(
            router
                .clone()
                .oneshot(multipart(&[], &wav()))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            router
                .clone()
                .oneshot(multipart(&[("model", MODEL_ID)], b"not WAV"))
                .await
                .unwrap()
                .status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            router
                .oneshot(
                    request("POST", "/v1/audio/transcriptions")
                        .body(Body::from("not multipart"))
                        .unwrap()
                )
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn wav_contract_refuses_declared_overlength_truncation_and_nonfinite_audio() {
        let mut overlength = wav();
        let data = overlength
            .windows(4)
            .position(|chunk| chunk == b"data")
            .unwrap();
        overlength[data + 4..data + 8].copy_from_slice(&(120u32 * 16000 * 2 + 2).to_le_bytes());
        assert!(crate::wav::decode(&overlength, Limits::default()).is_err());
        let mut truncated = wav();
        truncated.truncate(truncated.len() - 100);
        assert!(crate::wav::decode(&truncated, Limits::default()).is_err());
        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(
            &mut cursor,
            hound::WavSpec {
                channels: 1,
                sample_rate: 16000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )
        .unwrap();
        writer.write_sample(f32::NAN).unwrap();
        writer.finalize().unwrap();
        assert!(crate::wav::decode(&cursor.into_inner(), Limits::default()).is_err());
    }
    #[tokio::test]
    async fn body_and_field_limits_are_enforced() {
        let (state, calls) = fixture(None, false);
        let router = router(state);
        let response = router
            .clone()
            .oneshot(multipart(&[("model", MODEL_ID)], &vec![0; MAX_BODY + 1]))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let response = router
            .oneshot(multipart(
                &[("model", MODEL_ID), ("prompt", &"x".repeat(1025))],
                &wav(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
    #[tokio::test(start_paused = true)]
    async fn stalled_upload_times_out_and_releases_admission() {
        struct Stalled;
        impl hyper::body::Body for Stalled {
            type Data = axum::body::Bytes;
            type Error = std::convert::Infallible;
            fn poll_frame(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>>
            {
                std::task::Poll::Pending
            }
        }
        let (state, calls) = fixture(None, false);
        let request = request("POST", "/v1/audio/transcriptions")
            .header("content-type", "multipart/form-data; boundary=fixture")
            .body(Body::new(Stalled))
            .unwrap();
        let response = router(state.clone()).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(state.gate.available_permits(), 1);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
    #[tokio::test]
    async fn busy_refuses_without_queue_and_dropped_request_cancels_worker() {
        let (entered, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let (state, calls) = fixture(Some(entered), false);
        let router = router(state.clone());
        let task = tokio::spawn(
            router
                .clone()
                .oneshot(multipart(&[("model", MODEL_ID)], &wav())),
        );
        let token = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        let response = router
            .oneshot(multipart(&[("model", MODEL_ID)], &wav()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        task.abort();
        let _ = task.await;
        assert!(token.is_cancelled());
        tokio::time::timeout(Duration::from_secs(2), async {
            while state.gate.available_permits() == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(!state.failed.load(Ordering::Acquire));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
    #[tokio::test]
    async fn backend_failure_is_sanitized_and_marks_worker_unavailable() {
        let (state, calls) = fixture(None, true);
        let router = router(state);
        let response = router
            .clone()
            .oneshot(multipart(&[("model", MODEL_ID)], &wav()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json_response(response).await["error"]["code"],
            "inference_error"
        );
        assert_eq!(
            router
                .clone()
                .oneshot(multipart(&[("model", MODEL_ID)], &wav()))
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            router
                .oneshot(request("GET", "/health").body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}
