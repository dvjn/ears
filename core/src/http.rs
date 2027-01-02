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
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(
        webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .filter_map(|c| reqwest::Certificate::from_der(c).ok()),
    );
    if no_certificates() {
        builder.tls_certs_only([])
    } else {
        builder
    }
}

fn no_certificates() -> bool {
    if cfg!(target_os = "android") {
        return false; // client_builder brings its own
    }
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

/// Local servers for the tests. Each returns its base URL.
#[cfg(test)]
pub(crate) mod test_server {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn listen() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        (listener, url)
    }

    /// Takes connections and never answers.
    pub fn mute() -> String {
        let (listener, url) = listen();
        std::mem::forget(listener);
        url
    }

    /// Answers every request with this JSON.
    pub fn answering(json: &'static str) -> String {
        answering_each(std::iter::repeat((200, json)))
    }

    /// Answers the requests in turn with these statuses and JSON, then hangs
    /// up on any more.
    pub fn answering_each(
        answers: impl IntoIterator<Item = (u16, &'static str), IntoIter: Send + 'static>,
    ) -> String {
        let (listener, url) = listen();
        let answers = answers.into_iter();
        std::thread::spawn(move || {
            for (mut conn, (status, json)) in listener.incoming().flatten().zip(answers) {
                let (mut request, mut buf) = (Vec::new(), [0; 4096]);
                while !complete(&request) {
                    match conn.read(&mut buf) {
                        Ok(n) if n > 0 => request.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let _ = write!(
                    conn,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{json}",
                    json.len()
                );
            }
        });
        url
    }

    /// The headers and the whole body they announce are in.
    fn complete(request: &[u8]) -> bool {
        let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
            return false;
        };
        let headers = String::from_utf8_lossy(&request[..end]).to_lowercase();
        let length = headers
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .map_or(0, |l| l.trim().parse().unwrap());
        request.len() >= end + 4 + length
    }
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
