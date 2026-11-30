//! Optional TLS and explicit out-of-band peer trust. No discovery or TOFU.
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::Arc,
};
use tokio_rustls::rustls::{
    self,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
};

pub fn private_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || (ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
        }
        IpAddr::V6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00 == 0xfc00),
    }
}

pub fn endpoint(value: &str) -> Result<SocketAddr, String> {
    let uri: axum::http::Uri = value
        .parse()
        .map_err(|_| "peer must be https://private-IP:port")?;
    if uri.scheme_str() != Some("https") || uri.path() != "/" || uri.query().is_some() {
        return Err("peer must be https://private-IP:port without a path or query".into());
    }
    let address: SocketAddr = uri
        .authority()
        .ok_or("peer authority missing")?
        .as_str()
        .parse()
        .map_err(|_| "peer must use a numeric IP and explicit port")?;
    if !private_address(address.ip()) || address.port() == 0 {
        return Err("peer must use a private/loopback IP and nonzero port".into());
    }
    Ok(address)
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let metadata = std::fs::metadata(path).map_err(|_| "TLS file unavailable")?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err("TLS file must be a bounded regular file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| "TLS file unavailable")?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "TLS file read failed")?;
    if bytes.len() as u64 > limit {
        return Err("TLS file exceeded size limit".into());
    }
    Ok(bytes)
}

fn certificate(path: &Path) -> Result<CertificateDer<'static>, String> {
    let bytes = read_bounded(path, 64 * 1024)?;
    let certificates: Vec<_> = rustls_pemfile::certs(&mut &bytes[..])
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid certificate PEM")?;
    if certificates.len() != 1 {
        return Err("exactly one peer/server leaf certificate is required".into());
    }
    Ok(certificates.into_iter().next().unwrap())
}

fn fingerprint(cert: &CertificateDer<'_>) -> String {
    format!("{:x}", Sha256::digest(cert.as_ref()))
}

pub fn server(cert: &Path, key: &Path) -> Result<tokio_rustls::TlsAcceptor, String> {
    let cert = certificate(cert)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(key)
            .map_err(|_| "TLS private key unavailable")?
            .permissions()
            .mode()
            & 0o077
            != 0
        {
            return Err("TLS private key must not be accessible by group/other users".into());
        }
    }
    let bytes = read_bounded(key, 16 * 1024)?;
    let key = rustls_pemfile::private_key(&mut &bytes[..])
        .map_err(|_| "invalid private key PEM")?
        .ok_or("private key PEM missing")?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| "TLS protocols unavailable")?
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .map_err(|_| "TLS certificate/key mismatch or unsupported key")?;
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

#[derive(Debug)]
struct PinnedVerifier {
    standard: Arc<WebPkiServerVerifier>,
    fingerprint: String,
}
impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if fingerprint(cert) != self.fingerprint {
            return Err(rustls::Error::General(
                "peer certificate pin changed".into(),
            ));
        }
        // Pinning supplements, never disables, validity/name/chain/signature checks.
        self.standard
            .verify_server_cert(cert, intermediates, name, ocsp, now)
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.standard
            .verify_tls12_signature(message, cert, signature)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.standard
            .verify_tls13_signature(message, cert, signature)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.standard.supported_verify_schemes()
    }
}

pub fn client(cert: &Path, expected: &str) -> Result<tokio_rustls::TlsConnector, String> {
    if expected.len() != 64 || !expected.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("peer SHA-256 must be 64 hex characters, confirmed out of band".into());
    }
    let cert = certificate(cert)?;
    let actual = fingerprint(&cert);
    if !actual.eq_ignore_ascii_case(expected) {
        return Err("peer certificate does not match the explicitly approved SHA-256".into());
    }
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).map_err(|_| "invalid trust certificate")?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let standard = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .map_err(|_| "peer certificate is not a valid trust anchor")?;
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| "TLS protocols unavailable")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedVerifier {
            standard,
            fingerprint: actual,
        }))
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(Arc::new(config)))
}

#[cfg(test)]
pub(crate) use tests::TestCertificate;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoints_never_downgrade_resolve_names_or_use_public_addresses() {
        for value in [
            "http://127.0.0.1:1",
            "https://example.test:443",
            "https://8.8.8.8:443",
            "https://0.0.0.0:443",
            "https://127.0.0.1:0",
            "https://127.0.0.1:443/path",
            "https://127.0.0.1:443/?token=secret",
            "https://user@127.0.0.1:443",
        ] {
            assert!(endpoint(value).is_err(), "{value}");
        }
        for value in [
            "https://127.0.0.1:443",
            "https://192.168.1.2:443/",
            "https://[::1]:443",
            "https://[fd00::1]:443",
            "https://100.64.0.1:443",
        ] {
            assert!(endpoint(value).is_ok(), "{value}");
        }
    }
    #[test]
    fn pin_is_additional_to_name_time_and_signature_validation() {
        let cert = TestCertificate::new();
        let der = certificate(&cert.cert).unwrap();
        let pin = fingerprint(&der);
        assert!(client(&cert.cert, &"0".repeat(64)).is_err());
        let mut roots = rustls::RootCertStore::empty();
        roots.add(der.clone()).unwrap();
        let standard = WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::new(rustls::crypto::ring::default_provider()),
        )
        .build()
        .unwrap();
        let verifier = PinnedVerifier {
            standard,
            fingerprint: pin,
        };
        let name = ServerName::IpAddress("127.0.0.1".parse::<IpAddr>().unwrap().into());
        assert!(
            verifier
                .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
                .is_ok()
        );
        let wrong = ServerName::IpAddress("127.0.0.2".parse::<IpAddr>().unwrap().into());
        assert!(
            verifier
                .verify_server_cert(&der, &[], &wrong, &[], UnixTime::now())
                .is_err()
        );
        let expired = UnixTime::since_unix_epoch(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                + std::time::Duration::from_secs(3 * 86400),
        );
        assert!(
            verifier
                .verify_server_cert(&der, &[], &name, &[], expired)
                .is_err()
        );
        let other = TestCertificate::new();
        assert!(
            verifier
                .verify_server_cert(
                    &certificate(&other.cert).unwrap(),
                    &[],
                    &name,
                    &[],
                    UnixTime::now()
                )
                .is_err()
        );
    }
    pub(crate) struct TestCertificate {
        pub cert: std::path::PathBuf,
        pub key: std::path::PathBuf,
        directory: std::path::PathBuf,
    }
    impl TestCertificate {
        pub fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let parent = if Path::new("/tmp/opencode").is_dir() {
                std::path::PathBuf::from("/tmp/opencode")
            } else {
                std::env::temp_dir()
            };
            let directory = parent.join(format!(
                "arxell-test-cert-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&directory).unwrap();
            let cert = directory.join("certificate.pem");
            let key = directory.join("private.pem");
            let output = std::process::Command::new("openssl")
                .args([
                    "req",
                    "-x509",
                    "-newkey",
                    "ec",
                    "-pkeyopt",
                    "ec_paramgen_curve:P-256",
                    "-nodes",
                    "-subj",
                    "/CN=Arxell disposable test",
                    "-addext",
                    "subjectAltName=IP:127.0.0.1",
                    "-addext",
                    "basicConstraints=critical,CA:FALSE",
                    "-days",
                    "1",
                    "-out",
                ])
                .arg(&cert)
                .arg("-keyout")
                .arg(&key)
                .output()
                .expect("optional LAN tests require OpenSSL for disposable certificates");
            assert!(
                output.status.success(),
                "disposable certificate generation failed"
            );
            Self {
                cert,
                key,
                directory,
            }
        }
        pub fn pin(&self) -> String {
            fingerprint(&certificate(&self.cert).unwrap())
        }
    }
    impl Drop for TestCertificate {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.key);
            let _ = std::fs::remove_file(&self.cert);
            let _ = std::fs::remove_dir(&self.directory);
        }
    }
}
