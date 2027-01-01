// Root certificates for Android, whose own store is only reachable through
// JNI: Mozilla's, bundled.

use std::sync::Arc;

use webpki_root_certs::TLS_SERVER_ROOT_CERTS as ROOTS;

/// For reqwest.
pub fn http_roots() -> impl Iterator<Item = reqwest::Certificate> {
    ROOTS
        .iter()
        .filter_map(|c| reqwest::Certificate::from_der(c).ok())
}

/// rustls config for the streaming websocket.
pub fn websocket_config() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}
