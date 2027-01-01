// Live preview over ears-stt's streaming websocket.
//
// Audio goes up as 16 kHz mono s16le frames; the server answers with
// "commit" (text that won't change) and "partial" (the volatile tail) messages,
// which are forwarded to the UI as the same `LiveCommit` / `LivePartial`
// events the batch preview uses. The final transcript still comes from one
// batch pass over the whole recording, so the preview only has to be close.

use futures_util::{SinkExt, StreamExt};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

use crate::session::ApiConfig;
use crate::{Event, EventSink};

/// A send the server doesn't take for this long: it is gone, even if the
/// connection never says so.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Converts mono audio from the device rate to 16 kHz as it arrives. Linear
/// interpolation is plenty for a preview; the final pass resamples properly.
pub struct LinearResampler {
    step: f64, // source samples per output sample
    pos: f64,  // read position in `buf`
    buf: Vec<f32>,
}

impl LinearResampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Self {
        Self {
            step: from_rate as f64 / to_rate as f64,
            pos: 0.0,
            buf: Vec::new(),
        }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        self.buf.extend_from_slice(input);
        let mut out = Vec::with_capacity((input.len() as f64 / self.step) as usize + 1);
        while self.pos + 1.0 < self.buf.len() as f64 {
            let i = self.pos as usize;
            let frac = (self.pos - i as f64) as f32;
            out.push(self.buf[i] * (1.0 - frac) + self.buf[i + 1] * frac);
            self.pos += self.step;
        }
        let consumed = (self.pos as usize).min(self.buf.len());
        self.buf.drain(..consumed);
        self.pos -= consumed as f64;
        out
    }
}

/// Stream 16 kHz audio from `audio` to ears-stt until the channel closes, then
/// wait briefly for the server's final words. Sets `connected` once the
/// websocket is up so the caller can skip its per-utterance batch preview;
/// while it isn't up, or once sending fails, the batch preview carries on.
pub async fn run(
    events: Arc<dyn EventSink>,
    config: ApiConfig,
    mut audio: UnboundedReceiver<Vec<f32>>,
    connected: Arc<AtomicBool>,
    committed: Arc<Mutex<String>>,
) {
    let mut url = crate::providers::stream_url(&config.base_url);
    let mut query = vec![format!("model={}", config.model)];
    if let Some(lang) = &config.language {
        query.push(format!("language={lang}"));
    }
    url = format!("{url}?{}", query.join("&"));

    let mut request = match url.into_client_request() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[stream] bad url: {e}");
            return;
        }
    };
    if !config.api_key.is_empty() {
        if let Ok(v) = format!("Bearer {}", config.api_key).parse() {
            request.headers_mut().insert("Authorization", v);
        }
    }

    let connect = tokio::time::timeout(Duration::from_secs(3), connect_ws(request));
    let ws = match connect.await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(e)) => {
            eprintln!("[stream] connect failed, using batch preview: {e}");
            return;
        }
        Err(_) => {
            eprintln!("[stream] connect timed out, using batch preview");
            return;
        }
    };
    connected.store(true, Ordering::Release);
    eprintln!("[stream] connected");
    let (mut tx, mut rx) = ws.split();

    // In a set, so it ends with this task.
    let mut reader = tokio::task::JoinSet::new();
    {
        let events = events.clone();
        reader.spawn(async move {
            while let Some(Ok(msg)) = rx.next().await {
                let Message::Text(text) = msg else { continue };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                let text = v["text"].as_str().unwrap_or_default().to_string();
                match v["type"].as_str() {
                    Some("commit") => {
                        let full = {
                            let mut c = committed.lock().unwrap();
                            c.push_str(&text);
                            c.trim().to_string()
                        };
                        events.emit(Event::LiveCommit(full));
                    }
                    Some("partial") => {
                        let text = text.trim().to_string();
                        events.emit(Event::LivePartial(text));
                    }
                    Some("final") => break,
                    Some("error") => {
                        let msg = v["message"].as_str().unwrap_or("stream error").to_string();
                        events.emit(Event::LiveError(msg));
                        break;
                    }
                    _ => {}
                }
            }
        });
    }

    let mut taken = true;
    while let Some(chunk) = audio.recv().await {
        let bytes: Vec<u8> = chunk
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        let send = tx.send(Message::Binary(bytes.into()));
        taken = matches!(tokio::time::timeout(SEND_TIMEOUT, send).await, Ok(Ok(())));
        if !taken {
            // The rest gets its preview from a request per utterance.
            connected.store(false, Ordering::Release);
            break;
        }
    }
    if taken {
        let close = tx.send(Message::Text(r#"{"type":"close"}"#.to_string().into()));
        let _ = tokio::time::timeout(SEND_TIMEOUT, close).await;
    }
    // The preview is only cosmetic once recording stops; don't hold up the
    // final pass for long.
    let _ = tokio::time::timeout(Duration::from_secs(2), reader.join_next()).await;
    if taken {
        let _ = tokio::time::timeout(Duration::from_secs(2), tx.close()).await;
    }
}

type Connected = (
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    tokio_tungstenite::tungstenite::handshake::client::Response,
);

async fn connect_ws(
    request: tokio_tungstenite::tungstenite::handshake::client::Request,
) -> tokio_tungstenite::tungstenite::Result<Connected> {
    #[cfg(target_os = "android")]
    return tokio_tungstenite::connect_async_tls_with_config(
        request,
        None,
        false,
        Some(tokio_tungstenite::Connector::Rustls(
            crate::tls::websocket_config(),
        )),
    )
    .await;
    #[cfg(not(target_os = "android"))]
    tokio_tungstenite::connect_async(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48k_to_16k_across_chunks() {
        let mut r = LinearResampler::new(48000, 16000);
        let input: Vec<f32> = (0..4800).map(|i| i as f32).collect();
        let mut out = Vec::new();
        for chunk in input.chunks(333) {
            out.extend(r.process(chunk));
        }
        assert!((out.len() as i64 - 1600).abs() <= 1);
        // Every third source sample.
        assert_eq!(out[10], 30.0);
        assert_eq!(out[1000], 3000.0);
    }

    #[test]
    fn same_rate_is_passthrough() {
        let mut r = LinearResampler::new(16000, 16000);
        let a = r.process(&[1.0, 2.0, 3.0]);
        let b = r.process(&[4.0]);
        assert_eq!([a, b].concat(), vec![1.0, 2.0, 3.0]);
    }

    struct Ignore;
    impl EventSink for Ignore {
        fn emit(&self, _event: Event) {}
    }

    /// As when the network goes away mid-dictation: the connection stays open
    /// and nothing sent gets through.
    #[tokio::test]
    async fn a_server_that_stops_reading_does_not_hold_up_the_end() {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(4096).unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = socket.listen(1).unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (accepted, was_accepted) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (conn, _) = listener.accept().await.unwrap();
            let _ws = tokio_tungstenite::accept_async(conn).await.unwrap();
            accepted.send(()).unwrap();
            std::future::pending::<()>().await
        });

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        // 8 MB, more than the socket buffers hold.
        for _ in 0..64 {
            tx.send(vec![0.1; 64 * 1024]).unwrap();
        }
        drop(tx); // the recording stopped
        let connected = Arc::new(AtomicBool::new(false));
        let run = run(
            Arc::new(Ignore),
            crate::session::Session::fake_config(url),
            rx,
            connected.clone(),
            Arc::default(),
        );
        let ended = tokio::time::timeout(Duration::from_secs(20), run).await;
        assert!(ended.is_ok(), "still sending to a dead server");
        was_accepted.await.unwrap();
        // The rest of the recording gets its preview from requests again.
        assert!(!connected.load(Ordering::Acquire));
    }
}
