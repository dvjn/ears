// Live dictation, on this device (see local.rs) or over the STANDARD OpenAI-compatible /v1/audio/transcriptions
// endpoint, with ears-stt's streaming websocket as a better live preview when
// the provider is an ears service (see stream.rs).
//
// Standard Whisper has no streaming API, so without ears-stt "live" is faked
// client-side:
//   * capture audio continuously,
//   * a simple energy VAD splits it at pauses into utterances,
//   * each finished utterance is transcribed with a normal batch request and
//     appended to the on-screen paragraph (live preview),
//   * the same silence detection drives auto-stop.
//
// On stop, the concatenated *speech* audio (silences trimmed by the VAD) is
// re-transcribed in a single pass for the most accurate final text. Trimming
// silence also avoids Whisper's "thank you" hallucinations on quiet audio, so
// this works even against vanilla OpenAI with no server-side VAD.

#[cfg(feature = "desktop")]
use anyhow::{anyhow, Result};
#[cfg(feature = "desktop")]
use cpal::traits::{DeviceTrait, StreamTrait};
#[cfg(feature = "desktop")]
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::stream::LinearResampler;
use crate::transcribe::{resample_to_16k, transcribe, TARGET_RATE};
use crate::{Event, EventSink};

// VAD tuning (milliseconds).
const FRAME_MS: f32 = 30.0; // analysis frame size
const SPEECH_ONSET_MS: f32 = 150.0; // voiced run needed to enter speech
const VOICE_MS: f32 = 60.0; // voiced run that breaks a silence; a click is shorter
const UTTERANCE_GAP_MS: f32 = 600.0; // silence run that ends an utterance
const PREROLL_MS: f32 = 200.0; // audio kept before onset so words aren't clipped
                               // During continuous speech (no pause), force a chunk after this long so the
                               // live transcript keeps flowing instead of waiting for a pause.
const MAX_SEGMENT_MS: f32 = 6000.0;

// A microphone that sends no audio (no callbacks, or only zeros) for MIC_WAIT
// after opening is reopened, up to MIC_RETRIES times, before giving up.
#[cfg(feature = "desktop")]
const MIC_WAIT: Duration = Duration::from_secs(2);
#[cfg(feature = "desktop")]
const MIC_RETRIES: u32 = 3;
#[cfg(feature = "desktop")]
const BUFFER_MS: u32 = 20;

#[derive(Clone)]
pub struct ApiConfig {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub language: Option<String>,
    /// Try ears-stt's streaming websocket for the live preview.
    pub stream: bool,
    /// Microphone id (see mics.rs); `None` uses the system default.
    pub input_device: Option<String>,
    /// Transcribe with these models on this device; the server fields above
    /// are unused then.
    pub device: Option<Arc<tinyasr::Models>>,
}

/// Outcome of finishing a live session. Distinguishing these lets the UI report
/// an accurate message instead of collapsing every empty result into
/// "No speech transcribed".
pub enum FinalTranscript {
    /// The best available transcript (final pass, or per-utterance preview).
    Text(String),
    /// Audio was captured but speech was never detected.
    NoSpeech,
    /// Speech was detected but transcription returned no text.
    NoText,
    /// Transcription failed and no preview text was available.
    Error(String),
}

/// What a session heard, for the final pass, which can be repeated.
pub struct Recording {
    samples: Vec<f32>, // at 16 kHz; empty when there was no speech to keep
    committed: String,
    had_speech: bool,
}

impl Recording {
    /// Transcribe all of it in one pass, as `config` says. An error is only
    /// about this pass: the live preview may still have brought some text.
    pub async fn transcribe(&self, config: &ApiConfig) -> Result<FinalTranscript, String> {
        if !self.samples.is_empty() {
            // Bound the final pass more tightly than per-utterance requests: the UI
            // is pinned in `Transcribing` until this returns, so a slow endpoint
            // shouldn't hold it for the full client timeout.
            let timeout = Some(Duration::from_secs(15));
            let text = transcribe(self.samples.clone(), config, timeout)
                .await
                .map_err(|e| e.to_string())?;
            if !text.trim().is_empty() {
                return Ok(FinalTranscript::Text(text.trim().to_string()));
            }
        }
        // Per-utterance previews are our fallback when the final pass can't
        // improve on them.
        Ok(if !self.committed.is_empty() {
            FinalTranscript::Text(self.committed.clone())
        } else if self.had_speech {
            FinalTranscript::NoText
        } else {
            FinalTranscript::NoSpeech
        })
    }
}

pub struct Session {
    id: u64,
    stop: Arc<AtomicBool>,
    committed: Arc<Mutex<String>>, // live preview (per-utterance concatenation)
    speech_audio: Arc<Mutex<Vec<f32>>>, // concatenated speech at device rate
    sample_rate: u32,
    config: ApiConfig,
    last_activity: Arc<Mutex<Instant>>,
    had_speech: Arc<AtomicBool>,
    mic_failed: Arc<AtomicBool>,
    sink: Arc<Mutex<Option<UnboundedSender<Vec<f32>>>>>,
    capture_thread: Option<std::thread::JoinHandle<()>>,
    proc_task: Option<tokio::task::JoinHandle<()>>,
    stream_task: Option<tokio::task::JoinHandle<()>>,
}

impl Session {
    /// Start a session on audio the caller pushes: mono f32 at `sample_rate`.
    /// Must be called from within a tokio runtime, like [`start`].
    pub fn start(config: ApiConfig, sample_rate: u32, events: Arc<dyn EventSink>) -> Session {
        let (tx, rx) = unbounded_channel::<Vec<f32>>();
        let committed = Arc::new(Mutex::new(String::new()));
        let speech_audio = Arc::new(Mutex::new(Vec::<f32>::new()));
        let last_activity = Arc::new(Mutex::new(Instant::now()));
        let had_speech = Arc::new(AtomicBool::new(false));

        // Streaming live preview: a second copy of the audio goes to the model on
        // this device or to ears-stt's websocket.
        let streaming = Arc::new(AtomicBool::new(config.device.is_some()));
        let (stream_tx, stream_task) = if let Some(models) = config.device.clone() {
            let (stx, srx) = unbounded_channel::<Vec<f32>>();
            let (events, committed) = (events.clone(), committed.clone());
            let task = tokio::task::spawn_blocking(move || {
                crate::local::live(&models, &*events, srx, &committed)
            });
            (Some(stx), Some(task))
        } else if config.stream {
            let (stx, srx) = unbounded_channel::<Vec<f32>>();
            let task = tokio::spawn(crate::stream::run(
                events.clone(),
                config.clone(),
                srx,
                streaming.clone(),
                committed.clone(),
            ));
            (Some(stx), Some(task))
        } else {
            (None, None)
        };

        let proc_task = tokio::spawn(run_vad_loop(
            events,
            config.clone(),
            rx,
            sample_rate,
            Preview {
                committed: committed.clone(),
                stream_tx,
                streaming,
            },
            speech_audio.clone(),
            last_activity.clone(),
            had_speech.clone(),
        ));

        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Session {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            stop: Arc::new(AtomicBool::new(false)),
            committed,
            speech_audio,
            sample_rate,
            config,
            last_activity,
            had_speech,
            mic_failed: Arc::new(AtomicBool::new(false)),
            sink: Arc::new(Mutex::new(Some(tx))),
            capture_thread: None,
            proc_task: Some(proc_task),
            stream_task,
        }
    }

    /// Hand the session more audio; ignored once it is shutting down.
    pub fn push(&self, mono: Vec<f32>) {
        if let Some(tx) = &*self.sink.lock().unwrap() {
            let _ = tx.send(mono);
        }
    }

    /// True once speech has been detected and no voiced audio has arrived for
    /// `timeout`. Drives silence-based auto-stop.
    pub fn silent_for(&self, timeout: Duration) -> bool {
        self.had_speech.load(Ordering::Acquire)
            && self.last_activity.lock().unwrap().elapsed() >= timeout
    }

    /// How long no voiced audio has arrived, once speech has been heard.
    pub fn quiet_for(&self) -> Duration {
        if !self.had_speech.load(Ordering::Acquire) {
            return Duration::ZERO;
        }
        self.last_activity.lock().unwrap().elapsed()
    }

    /// Unique per session, so a watcher can tell its session from a newer one.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// True once the microphone stayed silent through every reopen.
    pub fn mic_failed(&self) -> bool {
        self.mic_failed.load(Ordering::Acquire)
    }

    /// Stop capture, finish pending utterances, then re-transcribe the full
    /// speech in one pass and return the most accurate final transcript.
    pub async fn shutdown(self) -> FinalTranscript {
        let config = self.config.clone();
        let recording = self.end().await;
        match recording.transcribe(&config).await {
            Ok(result) => result,
            // Surface the error only if we have nothing better to show.
            Err(e) if recording.committed.is_empty() => FinalTranscript::Error(e),
            Err(_) => FinalTranscript::Text(recording.committed),
        }
    }

    /// Stop capture, finish pending utterances, and hand over what was heard.
    pub async fn end(mut self) -> Recording {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.capture_thread.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = t.join();
            })
            .await;
        }
        // Sender dropped -> proc loop drains and ends, which closes the
        // stream's audio channel too.
        self.sink.lock().unwrap().take();
        if let Some(h) = self.proc_task.take() {
            let _ = h.await;
        }
        if let Some(h) = self.stream_task.take() {
            let _ = h.await;
        }

        let speech = self.speech_audio.lock().unwrap().clone();
        let committed = self.committed.lock().unwrap().trim().to_string();
        let had_speech = self.had_speech.load(Ordering::Acquire);

        let sr = self.sample_rate;
        let samples = tokio::task::spawn_blocking(move || resample_to_16k(speech, sr))
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default();
        Recording {
            samples,
            committed,
            had_speech,
        }
    }
}

impl Drop for Session {
    /// Graceful teardown goes through `shutdown()`, which consumes `self`. If a
    /// session is instead dropped directly (e.g. app quit while recording), make
    /// sure the capture thread and processing task don't keep running and
    /// holding the input stream.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.sink.lock().unwrap().take();
        if let Some(t) = self.proc_task.take() {
            t.abort();
        }
        if let Some(t) = self.stream_task.take() {
            t.abort();
        }
        // The capture thread observes `stop` and exits on its own; we don't join
        // here to avoid blocking in a Drop.
    }
}

/// Open the microphone and start a session on it. Must be called from within
/// a tokio runtime: the VAD and the live preview run as tasks on it.
#[cfg(feature = "desktop")]
pub fn start(config: ApiConfig, events: Arc<dyn EventSink>) -> Result<Session> {
    let device = crate::mics::open(config.input_device.as_deref())?;
    let dev_config = device.default_input_config()?;
    let mut stream_config = dev_config.config();
    let sample_rate = stream_config.sample_rate;
    // Ask for audio every ~20 ms. The default can be hundreds of
    // milliseconds, which reaches the level meter and live preview in bursts.
    let frames = sample_rate * BUFFER_MS / 1000;
    if let cpal::SupportedBufferSize::Range { min, max } = dev_config.buffer_size() {
        if (*min..=*max).contains(&frames) {
            stream_config.buffer_size = cpal::BufferSize::Fixed(frames);
        }
    }
    let channels = stream_config.channels as usize;
    // Record f32 when the device offers it at this layout (a pulse source
    // always does), else in the device's own format.
    let f32_ok = device.supported_input_configs()?.any(|r| {
        r.sample_format() == SampleFormat::F32
            && r.channels() == stream_config.channels
            && (r.min_sample_rate()..=r.max_sample_rate()).contains(&sample_rate)
    });
    let sample_format = if f32_ok {
        SampleFormat::F32
    } else {
        dev_config.sample_format()
    };

    let mut session = Session::start(config, sample_rate, events);

    // Audio capture thread: pushes mono f32 chunks (at device rate) to the
    // channel, reopening a microphone that sends no audio.
    let stop_capture = session.stop.clone();
    let mic_failed_capture = session.mic_failed.clone();
    // Callbacks reach the VAD loop through this slot. Stopping empties it,
    // which ends the loop even if a stream is stuck inside the audio backend
    // and never gets dropped.
    let capture_sink = session.sink.clone();
    let capture_thread = std::thread::spawn(move || {
        let heard = Arc::new(AtomicBool::new(false));
        let send = {
            let heard = heard.clone();
            move |mono: Vec<f32>| {
                if mono.iter().any(|s| *s != 0.0) {
                    heard.store(true, Ordering::Release);
                }
                if let Some(tx) = &*capture_sink.lock().unwrap() {
                    let _ = tx.send(mono);
                }
            }
        };
        // Each attempt owns its stream on its own thread until `close` is
        // set. Opening can block (on PulseAudio, play() waits for the first
        // audio), so the loop below never waits on a device directly.
        let open = |close: Arc<AtomicBool>| {
            let device = device.clone();
            let send = send.clone();
            std::thread::spawn(move || {
                let stream = match sample_format {
                    SampleFormat::F32 => build::<f32>(&device, stream_config, send),
                    SampleFormat::I16 => build::<i16>(&device, stream_config, send),
                    SampleFormat::I32 => build::<i32>(&device, stream_config, send),
                    fmt => Err(anyhow!("unsupported sample format: {fmt}")),
                };
                let stream = match stream.and_then(|s| s.play().map(|_| s).map_err(Into::into)) {
                    Ok(s) => s,
                    Err(e) => return eprintln!("[live] opening the microphone failed: {e}"),
                };
                while !close.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                drop(stream);
            });
        };

        for attempt in 0..=MIC_RETRIES {
            if attempt > 0 {
                eprintln!(
                    "[live] no audio from the microphone, reopening it ({attempt}/{MIC_RETRIES})"
                );
            }
            let close = Arc::new(AtomicBool::new(false));
            open(close.clone());
            let opened = Instant::now();
            while !stop_capture.load(Ordering::Acquire)
                && (heard.load(Ordering::Acquire) || opened.elapsed() < MIC_WAIT)
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            close.store(true, Ordering::Release);
            if stop_capture.load(Ordering::Acquire) {
                return;
            }
        }
        eprintln!("[live] still no audio from the microphone, giving up");
        mic_failed_capture.store(true, Ordering::Release);
    });

    eprintln!(
        "[live] capture started: device_rate={sample_rate} channels={channels} buffer={:?}",
        stream_config.buffer_size
    );

    session.capture_thread = Some(capture_thread);
    Ok(session)
}

/// An input stream that hands `send` mono f32 chunks, whatever the device's
/// sample type and channel count.
#[cfg(feature = "desktop")]
fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    send: impl Fn(Vec<f32>) + Send + 'static,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mono = data
                .chunks(channels)
                .map(|frame| {
                    frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32
                })
                .collect();
            send(mono);
        },
        |err| eprintln!("live audio stream error: {err}"),
        None,
    )?;
    Ok(stream)
}

/// Where live-preview text comes from: the ears-stt websocket when it is
/// connected, otherwise a batch request per utterance.
struct Preview {
    committed: Arc<Mutex<String>>,
    stream_tx: Option<UnboundedSender<Vec<f32>>>,
    streaming: Arc<AtomicBool>,
}

#[allow(clippy::too_many_arguments)]
async fn run_vad_loop(
    events: Arc<dyn EventSink>,
    config: ApiConfig,
    mut rx: UnboundedReceiver<Vec<f32>>,
    sample_rate: u32,
    preview: Preview,
    speech_audio: Arc<Mutex<Vec<f32>>>,
    last_activity: Arc<Mutex<Instant>>,
    had_speech: Arc<AtomicBool>,
) {
    let Preview {
        committed,
        stream_tx,
        streaming,
    } = preview;
    let mut resampler = LinearResampler::new(sample_rate, TARGET_RATE);
    let frame_len = ((sample_rate as f32 * FRAME_MS / 1000.0) as usize).max(1);
    let preroll = (sample_rate as f32 * PREROLL_MS / 1000.0) as usize;

    let mut noise = 0.01f32; // adaptive ambient-noise estimate
    let mut voiced_ms = 0.0f32;
    let mut silence_ms = 0.0f32;
    let mut in_speech = false;
    let mut seg: Vec<f32> = Vec::new();
    let mut acc: Vec<f32> = Vec::new();
    let mut listening = false;

    // The preview requests run beside this loop: waiting for a slow server here
    // would look like silence and stop the recording mid-sentence. They end
    // with this task, as it owns the set.
    let speaking = Arc::new(AtomicBool::new(false));
    let (utterances, queue) = unbounded_channel::<Vec<f32>>();
    let mut previews = tokio::task::JoinSet::new();
    previews.spawn(preview_utterances(
        events.clone(),
        config,
        sample_rate,
        queue,
        committed,
        speaking.clone(),
    ));
    // Keep an utterance for the final pass and, unless the streaming preview
    // is running, transcribe it for preview.
    let finish = |utt: Vec<f32>| {
        speech_audio.lock().unwrap().extend_from_slice(&utt);
        if !streaming.load(Ordering::Acquire) {
            let _ = utterances.send(utt);
        }
    };

    while let Some(chunk) = rx.recv().await {
        // A microphone can deliver only zeros while it wakes up (a Bluetooth
        // headset switching profiles, say): only real audio counts.
        if !listening && chunk.iter().any(|s| *s != 0.0) {
            listening = true;
            events.emit(Event::Listening);
        }
        if let Some(stx) = &stream_tx {
            let _ = stx.send(resampler.process(&chunk));
        }
        acc.extend_from_slice(&chunk);
        while acc.len() >= frame_len {
            let frame: Vec<f32> = acc.drain(..frame_len).collect();
            seg.extend_from_slice(&frame);

            let rms = (frame.iter().map(|x| x * x).sum::<f32>() / frame.len() as f32).sqrt();
            // The noise estimate follows the quietest frames, during speech too:
            // down fast, up by about 1.4 dB a second. Averaging would let quiet
            // speech raise it. Zeros are a microphone still waking up.
            if rms > 0.0 {
                noise = if rms < noise {
                    noise * 0.8 + rms * 0.2
                } else {
                    (noise * 1.005).min(rms)
                };
            }
            let threshold = noise * 3.0 + 0.001;
            // Feeds the overlay's waveform, every frame (~33 Hz).
            events.emit(Event::MicLevel(rms));

            if rms > threshold {
                voiced_ms += FRAME_MS;
                if voiced_ms >= VOICE_MS {
                    silence_ms = 0.0;
                    *last_activity.lock().unwrap() = Instant::now();
                }
                if !in_speech && voiced_ms >= SPEECH_ONSET_MS {
                    in_speech = true;
                    speaking.store(true, Ordering::Release);
                    had_speech.store(true, Ordering::Release);
                    // Show an activity cue while the current utterance is spoken.
                    events.emit(Event::LivePartial("…".into()));
                }
            } else {
                silence_ms += FRAME_MS;
                voiced_ms = 0.0;
                if !in_speech {
                    // Keep only a short pre-roll so the segment buffer doesn't
                    // grow during quiet periods.
                    if seg.len() > preroll {
                        let excess = seg.len() - preroll;
                        seg.drain(..excess);
                    }
                } else if silence_ms >= UTTERANCE_GAP_MS {
                    in_speech = false;
                    speaking.store(false, Ordering::Release);
                    finish(std::mem::take(&mut seg));
                }
            }

            // Force a chunk during long continuous speech so transcription
            // doesn't stall waiting for a pause.
            if in_speech {
                let seg_ms = seg.len() as f32 / sample_rate as f32 * 1000.0;
                if seg_ms >= MAX_SEGMENT_MS {
                    finish(std::mem::take(&mut seg));
                }
            }
        }
    }

    // Channel closed (stopping): flush a trailing in-progress utterance, and
    // wait for the previews, the fallback when the final pass fails.
    speaking.store(false, Ordering::Release);
    if in_speech && seg.iter().any(|s| *s != 0.0) {
        finish(seg);
    }
    drop(utterances);
    previews.join_next().await;
}

/// The batch live preview: transcribe each utterance in turn and append it to
/// the committed text.
async fn preview_utterances(
    events: Arc<dyn EventSink>,
    config: ApiConfig,
    sample_rate: u32,
    mut queue: UnboundedReceiver<Vec<f32>>,
    committed: Arc<Mutex<String>>,
    speaking: Arc<AtomicBool>,
) {
    while let Some(utt) = queue.recv().await {
        let samples =
            match tokio::task::spawn_blocking(move || resample_to_16k(utt, sample_rate)).await {
                Ok(Ok(s)) => s,
                _ => continue,
            };
        match transcribe(samples, &config, None).await {
            Ok(text) => {
                let text = text.trim();
                if !text.is_empty() {
                    let full = {
                        let mut c = committed.lock().unwrap();
                        if !c.is_empty() {
                            c.push(' ');
                        }
                        c.push_str(text);
                        c.clone()
                    };
                    events.emit(Event::LiveCommit(full));
                }
                // While the next utterance is spoken, its activity cue stays.
                if !speaking.load(Ordering::Acquire) {
                    events.emit(Event::LivePartial(String::new()));
                }
            }
            Err(e) => {
                events.emit(Event::LiveError(e.to_string()));
                // Stopped, and the server isn't answering: go on to the final
                // pass instead of timing out once per utterance left. After an
                // error it did answer with, the rest may still work.
                let dead = e
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(|e| e.is_timeout() || e.is_connect());
                if dead && queue.is_closed() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
impl Session {
    pub(crate) fn fake_config(base_url: String) -> ApiConfig {
        ApiConfig {
            api_key: String::new(),
            base_url,
            model: String::new(),
            language: None,
            stream: false,
            input_device: None,
            device: None,
        }
    }

    /// A session with no microphone: the tests send audio to its `sink`.
    pub(crate) fn fake(config: ApiConfig, events: Arc<dyn EventSink>) -> Session {
        let (tx, rx) = unbounded_channel();
        let mut session = Session {
            id: u64::MAX,
            stop: Arc::default(),
            committed: Arc::default(),
            speech_audio: Arc::default(),
            sample_rate: TARGET_RATE,
            config: config.clone(),
            last_activity: Arc::new(Mutex::new(Instant::now())),
            had_speech: Arc::default(),
            mic_failed: Arc::default(),
            sink: Arc::new(Mutex::new(Some(tx))),
            capture_thread: None,
            proc_task: None,
            stream_task: None,
        };
        session.proc_task = Some(tokio::spawn(run_vad_loop(
            events,
            config,
            rx,
            TARGET_RATE,
            Preview {
                committed: session.committed.clone(),
                stream_tx: None,
                streaming: Arc::default(),
            },
            session.speech_audio.clone(),
            session.last_activity.clone(),
            session.had_speech.clone(),
        )));
        session
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::test_server::{answering, answering_each, mute};

    struct Ignore;
    impl EventSink for Ignore {
        fn emit(&self, _event: Event) {}
    }

    /// `ms` of sound at this level.
    fn hear(session: &Session, level: f32, ms: usize) {
        let samples = vec![level; TARGET_RATE as usize * ms / 1000];
        let sink = session.sink.lock().unwrap();
        sink.as_ref().unwrap().send(samples).unwrap();
    }

    #[tokio::test]
    async fn a_slow_server_does_not_look_like_silence() {
        let session = Session::fake(Session::fake_config(mute()), Arc::new(Ignore));
        // One utterance, whose preview request gets no answer.
        hear(&session, 0.3, 600);
        hear(&session, 0.001, 800);
        // Still talking for a while after it.
        for _ in 0..30 {
            hear(&session, 0.3, 60);
            tokio::time::sleep(Duration::from_millis(60)).await;
            assert!(!session.silent_for(Duration::from_secs(1)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_dead_server_does_not_hold_up_the_end() {
        let session = Session::fake(Session::fake_config(mute()), Arc::new(Ignore));
        for _ in 0..5 {
            hear(&session, 0.3, 600);
            hear(&session, 0.001, 800);
        }
        let stopped = tokio::time::Instant::now();
        let result = session.shutdown().await;
        assert!(matches!(result, FinalTranscript::Error(_)));
        // One request may have to time out (30 s), then the final pass (15 s).
        let took = stopped.elapsed();
        assert!(took < Duration::from_secs(50), "took {took:?}");
    }

    #[tokio::test]
    async fn one_error_does_not_lose_the_rest() {
        let url = answering_each([
            (503, "{}"),
            (200, r#"{"text":"two"}"#),
            (200, r#"{"text":"three"}"#),
            (503, "{}"), // the final pass
        ]);
        let session = Session::fake(Session::fake_config(url), Arc::new(Ignore));
        for _ in 0..3 {
            hear(&session, 0.3, 600);
            hear(&session, 0.001, 800);
        }
        // Stopped before any of them is answered.
        let FinalTranscript::Text(text) = session.shutdown().await else {
            panic!("no text");
        };
        assert_eq!(text, "two three");
    }

    #[tokio::test]
    async fn a_recording_can_be_transcribed_again() {
        let down = answering_each([
            (200, r#"{"text":"two"}"#),
            (503, "{}"), // the final pass
        ]);
        let config = Session::fake_config(down);
        let session = Session::fake(config.clone(), Arc::new(Ignore));
        hear(&session, 0.3, 600);
        hear(&session, 0.001, 800);
        let recording = session.end().await;
        // Some text from the preview doesn't hide that the final pass failed.
        assert!(recording.transcribe(&config).await.is_err());
        assert_eq!(recording.committed, "two");
        let up = Session::fake_config(answering(r#"{"text":"one two"}"#));
        let Ok(FinalTranscript::Text(text)) = recording.transcribe(&up).await else {
            panic!("no text");
        };
        assert_eq!(text, "one two");
    }

    /// The seconds of audio kept for the final pass.
    async fn kept(mut session: Session) -> f32 {
        session.sink.lock().unwrap().take();
        session.proc_task.take().unwrap().await.unwrap();
        let samples = session.speech_audio.lock().unwrap().len();
        samples as f32 / TARGET_RATE as f32
    }

    #[tokio::test]
    async fn quiet_speech_is_kept() {
        let url = answering(r#"{"text":"words"}"#);
        let session = Session::fake(Session::fake_config(url), Arc::new(Ignore));
        hear(&session, 0.0003, 600);
        // 12 s at -45 dB, as a phone at arm's length records it.
        for _ in 0..20 {
            hear(&session, 0.0056, 300);
            hear(&session, 0.001, 90);
            hear(&session, 0.0056, 210);
        }
        hear(&session, 0.0003, 3000);
        let kept = kept(session).await;
        assert!((11.5..13.5).contains(&kept), "kept {kept} s");
    }

    #[tokio::test]
    async fn a_voice_getting_quieter_does_not_look_like_silence() {
        let session = Session::fake(Session::fake_config(mute()), Arc::new(Ignore));
        hear(&session, 0.0003, 600);
        hear(&session, 0.1, 600);
        for _ in 0..15 {
            hear(&session, 0.0056, 90);
            hear(&session, 0.0003, 30);
            tokio::time::sleep(Duration::from_millis(120)).await;
            assert!(!session.silent_for(Duration::from_secs(1)));
        }
    }

    #[tokio::test]
    async fn clicks_do_not_look_like_speech() {
        let session = Session::fake(Session::fake_config(mute()), Arc::new(Ignore));
        hear(&session, 0.3, 600);
        for _ in 0..12 {
            hear(&session, 0.05, 30);
            hear(&session, 0.001, 90);
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        assert!(session.silent_for(Duration::from_secs(1)));
    }

    #[tokio::test]
    async fn noise_is_not_kept() {
        let url = answering(r#"{"text":"words"}"#);
        let session = Session::fake(Session::fake_config(url), Arc::new(Ignore));
        // A noisy room, a sentence, then a fan that starts.
        hear(&session, 0.01, 10_000);
        hear(&session, 0.1, 2000);
        hear(&session, 0.05, 30_000);
        let kept = kept(session).await;
        assert!((2.0..8.0).contains(&kept), "kept {kept} s");
    }
}
