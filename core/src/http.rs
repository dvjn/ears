use std::sync::OnceLock;
use std::time::Duration;

/// Shared HTTP client for all provider requests. A request timeout is essential:
/// without it a hung endpoint would block `shutdown()` forever and wedge the
/// app's state machine in `Transcribing`. Reusing one client also keeps the
/// connection pool/TLS session warm across utterances.
pub fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        client_builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("failed to build reqwest client")
    })
}

/// What every client starts from. Without CA certificates reqwest builds no
/// client at all; one that trusts nobody still reaches http:// servers.
pub fn client_builder() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    if no_certificates() {
        builder.tls_certs_only([])
    } else {
        builder
    }
}

fn no_certificates() -> bool {
    static NONE: OnceLock<bool> = OnceLock::new();
    *NONE.get_or_init(|| {
        let built = reqwest::Client::builder().build();
        if let Err(e) = &built {
            eprintln!("[http] only http:// works: {e:?}");
        }
        built.is_err()
    })
}

/// Say why an https:// URL can't be reached when the system has no CA
/// certificates.
pub fn require_certificates(url: &str) -> std::result::Result<(), String> {
    let https = reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "https");
    if https && no_certificates() {
        return Err("Install ca-certificates for https, restart ears".to_string());
    }
    Ok(())
}

/// Validate a provider base URL before the stored bearer key is ever attached
/// to a request built from it. The key is a secret, so we refuse to send it to
/// non-http(s) schemes or to cloud/link-local metadata endpoints (a classic
/// SSRF target, e.g. `169.254.169.254`). Other private/LAN ranges are allowed
/// on purpose — this app legitimately supports self-hosted, OpenAI-compatible
/// transcription servers.
pub fn validate_base_url(base_url: &str) -> std::result::Result<(), String> {
    let url = reqwest::Url::parse(base_url).map_err(|_| "invalid base URL".to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("unsupported URL scheme: {}", url.scheme()));
    }
    let host = url
        .host_str()
        .ok_or_else(|| "base URL has no host".to_string())?;
    if host.starts_with("169.254.") {
        return Err("base URL host is not allowed".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_base_url;

    #[test]
    fn a_client_builds_without_certificates() {
        assert!(reqwest::Client::builder()
            .tls_certs_only([])
            .build()
            .is_ok());
    }

    #[test]
    fn base_urls() {
        assert!(validate_base_url("http://localhost:13278/v1").is_ok());
        assert!(validate_base_url("https://api.openai.com/v1").is_ok());
        assert!(validate_base_url("file:///etc/passwd").is_err());
        assert!(validate_base_url("http://169.254.169.254/latest").is_err());
        assert!(validate_base_url("not a url").is_err());
    }
}
