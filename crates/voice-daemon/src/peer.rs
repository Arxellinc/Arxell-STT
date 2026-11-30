//! Batch-only remote adapter, optional and explicit. One pinned TLS connection
//! per request; no DNS, proxy, redirects, retries, discovery or local fallback.
use crate::rest::{ApiToken, MODEL_ID};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Request},
};
use std::{net::SocketAddr, path::Path, time::Duration};
use tokio_rustls::{TlsConnector, rustls::pki_types::ServerName};
use voice_core::{
    cancel::CancelToken,
    engine::{EngineInfo, StreamHooks, StreamOutcome, StreamPreset},
    provider::{Capabilities, SttProvider},
    scheduler::MAX_TEXT_BYTES,
};

pub struct PeerProvider {
    address: SocketAddr,
    tls: TlsConnector,
    authorization: HeaderValue,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for PeerProvider {
    fn drop(&mut self) {
        // Gateway state is dropped inside its HTTP runtime. Never synchronously
        // drop a nested runtime there; this client has no blocking jobs to join.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl PeerProvider {
    pub fn new(url: &str, cert: &Path, pin: &str, token: ApiToken) -> Result<Self, String> {
        let address = crate::lan::endpoint(url)?;
        let tls = crate::lan::client(cert, pin)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| "peer runtime unavailable")?;
        let provider = Self {
            address,
            tls,
            authorization: token.authorization(),
            runtime: Some(runtime),
        };
        // No audio is sent during this authenticated capability check.
        let bytes = provider.request(
            "GET",
            "/health",
            Vec::new(),
            None,
            64 * 1024,
            &CancelToken::new(),
        )?;
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| "peer health is not valid JSON")?;
        let caps = &value["capabilities"];
        if value["model"] != MODEL_ID
            || value["status"] != "ready"
            || caps["batch"] != true
            || !caps["codecs"]
                .as_array()
                .is_some_and(|v| v.iter().any(|v| v == "wav"))
            || !caps["response_formats"]
                .as_array()
                .is_some_and(|v| v.iter().any(|v| v == "json"))
            || !caps["languages"]
                .as_array()
                .is_some_and(|v| v.iter().any(|v| v == "en"))
        {
            return Err(
                "peer is not ready or does not support the curated English WAV/JSON contract"
                    .into(),
            );
        }
        Ok(provider)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Vec<u8>,
        content_type: Option<&str>,
        limit: usize,
        cancel: &CancelToken,
    ) -> Result<Vec<u8>, String> {
        if cancel.is_cancelled() {
            return Err("remote request cancelled before sending".into());
        }
        self.runtime.as_ref().ok_or("peer runtime unavailable")?.block_on(async {
            let work = async {
                let stream = tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(self.address)).await
                    .map_err(|_| "peer connect deadline exceeded")?.map_err(|_| "peer connection failed; no retry")?;
                let name = ServerName::IpAddress(self.address.ip().into());
                // Credentials/audio are not written until certificate pin,
                // identity, validity and TLS handshake signature checks pass.
                let stream = tokio::time::timeout(Duration::from_secs(5), self.tls.connect(name, stream)).await
                    .map_err(|_| "peer TLS handshake deadline exceeded")?.map_err(|_| "peer TLS verification/handshake failed; trust was not changed")?;
                let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
                    .max_buf_size(16 * 1024).max_headers(32)
                    .handshake(hyper_util::rt::TokioIo::new(stream)).await.map_err(|_| "peer HTTP handshake failed")?;
                let _driver = AbortOnDrop(tokio::spawn(async move { let _ = connection.await; }));
                let mut request = Request::builder().method(method).uri(path)
                    .header("host", self.address.to_string()).header("authorization", self.authorization.clone())
                    .header("connection", "close");
                if let Some(content_type) = content_type { request = request.header("content-type", content_type); }
                let request = request.body(Body::from(body)).map_err(|_| "peer request construction failed")?;
                let response = sender.send_request(request).await.map_err(|_| "remote request failed; delivery may have started; not replayed")?;
                if !response.status().is_success() {
                    return Err(match response.status().as_u16() {
                        401 | 403 => "peer refused authentication/authority; no retry",
                        429 => "peer busy; request not queued or retried",
                        _ => "peer rejected request; no fallback or retry",
                    }.to_string());
                }
                to_bytes(Body::new(response.into_body()), limit).await.map(|bytes| bytes.to_vec()).map_err(|_| "remote response invalid or exceeded size limit; not replayed".to_string())
            };
            let cancelled = async { loop {
                if cancel.is_cancelled() { break; }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }};
            let deadline = if path == "/health" { 15 } else { 180 };
            tokio::select! {
                result = tokio::time::timeout(Duration::from_secs(deadline), work) => result.map_err(|_| "remote deadline exceeded; request may have run; not replayed".to_string())?,
                _ = cancelled => Err("remote request cancelled; connection closed; no replay".into()),
            }
        })
    }
}

impl SttProvider for PeerProvider {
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
            backend: "remote-tls".into(),
            device: self.address.to_string(),
        }
    }
    fn transcribe(&mut self, pcm: &[f32], cancel: &CancelToken) -> Result<String, String> {
        if pcm.is_empty()
            || pcm.len() > 120 * 16000
            || pcm.iter().any(|s| !s.is_finite() || s.abs() > 1.0)
        {
            return Err("invalid/oversized remote PCM".into());
        }
        if cancel.is_cancelled() {
            return Err("remote request cancelled before encoding".into());
        }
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
        .map_err(|_| "WAV encoding failed")?;
        for &sample in pcm {
            writer
                .write_sample(sample)
                .map_err(|_| "WAV encoding failed")?;
        }
        writer.finalize().map_err(|_| "WAV encoding failed")?;
        let boundary = "arxell-bounded-pcm-upload-v1";
        let wav = cursor.into_inner();
        // Refuse delimiter collisions before any request is sent.
        if wav
            .windows(boundary.len())
            .any(|bytes| bytes == boundary.as_bytes())
        {
            return Err("unexpected multipart boundary collision; no audio sent".into());
        }
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{MODEL_ID}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n").into_bytes();
        body.extend_from_slice(&wav);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let bytes = self.request(
            "POST",
            "/v1/audio/transcriptions",
            body,
            Some(&format!("multipart/form-data; boundary={boundary}")),
            MAX_TEXT_BYTES * 6 + 1024,
            cancel,
        )?;
        #[derive(serde::Deserialize)]
        struct Transcript {
            text: String,
        }
        let transcript: Transcript = serde_json::from_slice(&bytes)
            .map_err(|_| "invalid peer transcription JSON; not replayed")?;
        if transcript.text.len() > MAX_TEXT_BYTES {
            return Err("peer transcript exceeded text limit".into());
        }
        Ok(transcript.text)
    }
    fn stream(
        &mut self,
        _: &mut dyn StreamHooks,
        _: StreamPreset,
        _: &CancelToken,
    ) -> Result<StreamOutcome, String> {
        Err("remote streaming is unsupported; no batch emulation or mid-session fallback".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    const KEY: &str = "fixture-key-not-a-real-secret-123456";
    struct Server {
        address: SocketAddr,
        requests: Arc<AtomicUsize>,
        calls: Arc<AtomicUsize>,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Server {
        fn new(cert: &crate::lan::TestCertificate, fault: Option<u16>) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            let acceptor = crate::lan::server(&cert.cert, &cert.key).unwrap();
            let requests = Arc::new(AtomicUsize::new(0));
            let request_count = requests.clone();
            let (mut router, mut calls) = crate::rest::test_lan_router(address);
            if let Some(status) = fault {
                calls = Arc::new(AtomicUsize::new(0));
                let post_count = calls.clone();
                router = axum::Router::new()
                    .route("/health", axum::routing::get(|| async { axum::Json(serde_json::json!({"status":"ready","model":MODEL_ID,"capabilities":{"batch":true,"codecs":["wav"],"response_formats":["json"],"languages":["en"]}})) }))
                    .route("/v1/audio/transcriptions", axum::routing::post(move || { let calls = post_count.clone(); async move {
                        calls.fetch_add(1, Ordering::Relaxed);
                        if status == 200 { tokio::time::sleep(Duration::from_secs(60)).await; }
                        (axum::http::StatusCode::from_u16(status).unwrap(), [("location", "https://127.0.0.1:1/untrusted")], "fixture error")
                    }}));
            }
            router = router.layer(axum::middleware::from_fn(
                move |request: axum::extract::Request, next: axum::middleware::Next| {
                    request_count.fetch_add(1, Ordering::Relaxed);
                    async move { next.run(request).await }
                },
            ));
            let (stop, mut stopped) = tokio::sync::oneshot::channel();
            let thread = std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    let mut tasks = tokio::task::JoinSet::new();
                    loop {
                        tokio::select! {
                            _ = &mut stopped => break,
                            accepted = listener.accept() => {
                                let (stream, _) = accepted.unwrap(); let acceptor = acceptor.clone(); let router = router.clone();
                                tasks.spawn(async move {
                                    if let Ok(Ok(stream)) = tokio::time::timeout(Duration::from_secs(5), acceptor.accept(stream)).await {
                                        crate::rest::connection(stream, router).await;
                                    }
                                });
                            }
                            Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
                        }
                    }
                    tasks.shutdown().await;
                });
            });
            Self {
                address,
                requests,
                calls,
                stop: Some(stop),
                thread: Some(thread),
            }
        }
        fn peer(
            &self,
            cert: &crate::lan::TestCertificate,
            key: &str,
        ) -> Result<PeerProvider, String> {
            PeerProvider::new(
                &format!("https://{}", self.address),
                &cert.cert,
                &cert.pin(),
                ApiToken::new(key.into()).unwrap(),
            )
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(thread) = self.thread.take() {
                thread.join().unwrap();
            }
        }
    }
    #[test]
    fn pinned_tls_batch_uses_existing_contract_and_explicit_credentials() {
        let cert = crate::lan::TestCertificate::new();
        let server = Server::new(&cert, None);
        let mut peer = server.peer(&cert, KEY).unwrap();
        assert_eq!(
            peer.transcribe(&[0.0; 256], &CancelToken::new()).unwrap(),
            "fixture transcript"
        );
        assert_eq!(server.calls.load(Ordering::Relaxed), 1);
        assert_eq!(server.requests.load(Ordering::Relaxed), 2); // health, then one upload
        assert!(!peer.capabilities().streaming);
    }
    #[test]
    fn gateway_can_drop_peer_state_inside_an_async_runtime() {
        let cert = crate::lan::TestCertificate::new();
        let server = Server::new(&cert, None);
        let peer = server.peer(&cert, KEY).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            drop(peer);
        });
        assert_eq!(server.calls.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn changed_certificate_is_refused_before_credentials_or_audio() {
        let trusted = crate::lan::TestCertificate::new();
        let changed = crate::lan::TestCertificate::new();
        let server = Server::new(&changed, None);
        assert!(server.peer(&trusted, KEY).is_err());
        assert_eq!(server.requests.load(Ordering::Relaxed), 0);
        assert_eq!(server.calls.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn wrong_key_is_refused_before_audio() {
        let cert = crate::lan::TestCertificate::new();
        let server = Server::new(&cert, None);
        assert!(server.peer(&cert, &"x".repeat(32)).is_err());
        assert_eq!(server.requests.load(Ordering::Relaxed), 1);
        assert_eq!(server.calls.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn remote_failures_busy_and_redirects_are_never_replayed() {
        let cert = crate::lan::TestCertificate::new();
        for status in [302, 429, 500] {
            let server = Server::new(&cert, Some(status));
            let mut peer = server.peer(&cert, KEY).unwrap();
            assert!(peer.transcribe(&[0.0; 256], &CancelToken::new()).is_err());
            assert_eq!(server.calls.load(Ordering::Relaxed), 1);
            assert_eq!(server.requests.load(Ordering::Relaxed), 2);
        }
    }
    #[test]
    fn in_flight_cancellation_closes_connection_without_replay() {
        let cert = crate::lan::TestCertificate::new();
        let server = Server::new(&cert, Some(200));
        let mut peer = server.peer(&cert, KEY).unwrap();
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        let worker = std::thread::spawn(move || peer.transcribe(&[0.0; 256], &worker_cancel));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while server.calls.load(Ordering::Relaxed) == 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        cancel.cancel();
        assert!(worker.join().unwrap().unwrap_err().contains("cancelled"));
        assert_eq!(server.calls.load(Ordering::Relaxed), 1);
    }
}
