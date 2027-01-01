// Transcription on this device: TinyASR, a small speech model that runs on the
// CPU inside the app, with no server.
//
// Its two files (~35 MB compressed) are downloaded once, when the option is
// first chosen, so the shipped binary stays small and nobody else pays for
// them. English only: the model file also holds Russian and Ukrainian, and
// other languages need other files.

use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tinyasr::{Files, Models, Options, Transcription, Word};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::http::{client_builder, require_certificates};
use crate::{Event, EventSink};

const LANG: &str = "en";

/// Greedy decoding: on short phrases the beam returns nothing far more often,
/// and it is only slightly more accurate on long ones.
const BEAM: usize = 1;

/// Silence put around a recording (0.5 s at 16 kHz). Dictations are trimmed
/// close to the speech, and the voice detector misses short phrases that
/// start or end right at the edge.
const PAD: usize = 8000;

/// A model file, pinned to one revision and verified after download.
struct ModelFile {
    name: &'static str,
    url: &'static str,
    /// Of the compressed download.
    sha256: &'static str,
}

const ASR: ModelFile = ModelFile {
    name: "en-ru-uk.tzf",
    url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/a0af25f631486ab93cc7dcc692123e968d31830d/models/en-ru-uk.tzf.gz",
    sha256: "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
};
const VAD: ModelFile = ModelFile {
    name: "silero_vad.onnx",
    url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/a0af25f631486ab93cc7dcc692123e968d31830d/models/silero_vad.onnx.gz",
    sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
};

/// The models, loaded while this device is the one transcribing.
#[derive(Default)]
pub struct Device {
    models: Mutex<Option<Arc<Models>>>,
    /// Held while downloading or loading, so two callers never do it twice.
    busy: tokio::sync::Mutex<()>,
}

impl Device {
    /// Download the models if they aren't here yet, and load them.
    pub async fn prepare(&self, data_dir: Option<&Path>) -> Result<(), String> {
        let _busy = self.busy.lock().await;
        if self.loaded().is_some() {
            return Ok(());
        }
        let dir = models_dir(data_dir)?;
        for file in [&ASR, &VAD] {
            download(&dir, file).await.map_err(|e| {
                eprintln!("[local] downloading {} failed: {e:#}", file.name);
                match require_certificates(file.url) {
                    Err(why) => why,
                    Ok(()) => "Couldn't download the speech model".to_string(),
                }
            })?;
        }
        self.read(dir).await.map(|_| ())
    }

    /// The models, loaded from disk if needed. Never downloads: a dictation
    /// shouldn't wait for that.
    pub async fn load(&self, data_dir: Option<&Path>) -> Result<Arc<Models>, String> {
        let dir = models_dir(data_dir)?;
        if let Some(models) = self.loaded() {
            return Ok(models);
        }
        if ![&ASR, &VAD].iter().all(|f| dir.join(f.name).exists()) {
            return Err(if self.busy.try_lock().is_err() {
                "the speech model isn't ready yet. Try again in a moment.".to_string()
            } else {
                "the speech model isn't downloaded yet.".to_string()
            });
        }
        // Nothing left to download: at most, another caller is loading them,
        // as the app does when it starts.
        let _busy = self.busy.lock().await;
        if let Some(models) = self.loaded() {
            return Ok(models);
        }
        self.read(dir).await
    }

    /// Free the memory. A dictation still running keeps its own hold.
    pub fn unload(&self) {
        self.models.lock().unwrap().take();
    }

    fn loaded(&self) -> Option<Arc<Models>> {
        self.models.lock().unwrap().clone()
    }

    async fn read(&self, dir: PathBuf) -> Result<Arc<Models>, String> {
        let started = Instant::now();
        let read = tokio::task::spawn_blocking(move || {
            read_models(&dir).inspect_err(|_| {
                // Damaged files would fail forever: fetch them again next time.
                for file in [&ASR, &VAD] {
                    let _ = std::fs::remove_file(dir.join(file.name));
                }
            })
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r);
        match read {
            Ok(models) => {
                eprintln!("[local] models loaded in {:?}", started.elapsed());
                let models = Arc::new(models);
                *self.models.lock().unwrap() = Some(models.clone());
                Ok(models)
            }
            Err(e) => {
                eprintln!("[local] loading the models failed: {e:#}");
                Err("Couldn't load the speech model. Check again to download it anew.".into())
            }
        }
    }
}

fn models_dir(data_dir: Option<&Path>) -> Result<PathBuf, String> {
    data_dir
        .map(|d| d.join("tinyasr-models"))
        .ok_or_else(|| "There is no folder to keep the speech model in".to_string())
}

fn read_models(dir: &Path) -> Result<Models> {
    let asr = std::fs::read(dir.join(ASR.name))?;
    let vad = std::fs::read(dir.join(VAD.name))?;
    let mut models = Models::load(Files {
        asr: &asr,
        vad: &vad,
    })
    .map_err(|e| anyhow!(e))?;
    // Half the logical CPUs is about the number of real cores; past four there
    // is little to gain.
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    models.set_threads((cpus / 2).clamp(1, 4));
    Ok(models)
}

/// Fetch, verify and unpack one file, unless it is already there. Writes via a
/// temp file then renames, so an interrupted download leaves nothing behind
/// that looks complete.
async fn download(dir: &Path, file: &'static ModelFile) -> Result<()> {
    let path = dir.join(file.name);
    if path.exists() {
        return Ok(());
    }
    let packed = client()
        .get(file.url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let data = unpack(&packed, file.sha256)?;
        std::fs::create_dir_all(&dir).context("create models dir")?;
        let tmp = dir.join(format!("{}.part", file.name));
        std::fs::write(&tmp, &data).context("write model")?;
        std::fs::rename(&tmp, &path).context("finalize model")
    })
    .await?
}

fn unpack(packed: &[u8], sha256: &str) -> Result<Vec<u8>> {
    let got: String = Sha256::digest(packed)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != sha256 {
        return Err(anyhow!("checksum mismatch: {got}"));
    }
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(packed)
        .read_to_end(&mut data)
        .context("unpack")?;
    Ok(data)
}

/// Gives up when the connection stalls, not after a fixed time: the download
/// may be slow.
fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        client_builder()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .expect("failed to build download client")
    })
}

/// The final pass over a whole recording (16 kHz mono).
pub fn transcribe(models: &Models, samples: &[f32]) -> Result<String> {
    let mut pass = Transcription::new(models, LANG, BEAM).map_err(|e| anyhow!(e))?;
    pass.push(&[0.0; PAD]);
    pass.push(samples);
    pass.push(&[0.0; PAD]);
    pass.finish();
    let mut text = String::new();
    for words in pass {
        append(&mut text, &words);
    }
    Ok(text)
}

/// Live preview: transcribe 16 kHz audio as it arrives, until the channel
/// closes. Blocks, so it needs a thread of its own.
pub fn live(
    models: &Models,
    events: &dyn EventSink,
    mut audio: UnboundedReceiver<Vec<f32>>,
    committed: &Mutex<String>,
) {
    let clock = Instant::now();
    let options = Options {
        clock: Some(Box::new(move || clock.elapsed().as_secs_f64())),
        beam: BEAM,
        low_cpu: true,
        ..Options::default()
    };
    let mut session = match tinyasr::Session::new(models, LANG, options) {
        Ok(s) => s,
        Err(e) => return events.emit(Event::LiveError(e)),
    };
    let mut steady = Steady::default();
    let mut report = |updates: Vec<tinyasr::Event>| {
        for update in updates {
            match update {
                tinyasr::Event::Commit(words) => {
                    steady.commit(words.len());
                    let full = {
                        let mut c = committed.lock().unwrap();
                        append(&mut c, &words);
                        c.clone()
                    };
                    events.emit(Event::LiveCommit(full));
                }
                tinyasr::Event::Partial { mut open, tail } => {
                    open.extend(tail);
                    steady.partial(&mut open);
                    let mut text = String::new();
                    append(&mut text, &open);
                    events.emit(Event::LivePartial(text));
                }
                _ => {}
            }
        }
    };
    while let Some(mut chunk) = audio.blocking_recv() {
        // On a slow machine, catch up on everything that came in meanwhile.
        while let Ok(more) = audio.try_recv() {
            chunk.extend(more);
        }
        report(session.push(&chunk));
    }
    report(session.finish());
}

/// Keeps the open sentence still. The model goes over it again a few times a
/// second and keeps changing its mind about punctuation and capitals; a word
/// that is otherwise the same stays as first shown until it is final.
#[derive(Default)]
struct Steady {
    /// The words shown after the committed ones.
    shown: Vec<String>,
}

impl Steady {
    fn commit(&mut self, words: usize) {
        self.shown.drain(..words.min(self.shown.len()));
    }

    fn partial(&mut self, words: &mut [Word]) {
        for (word, shown) in words.iter_mut().zip(&self.shown) {
            if bare(&word.text).eq(bare(shown)) {
                word.text.clone_from(shown);
            }
        }
        self.shown = words.iter().map(|w| w.text.clone()).collect();
    }
}

/// A word without its case and punctuation.
fn bare(word: &str) -> impl Iterator<Item = char> + '_ {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
}

fn append(text: &mut String, words: &[Word]) {
    for word in words {
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn word(text: &str, join: bool) -> Word {
        Word {
            text: text.into(),
            start: 0.0,
            end: 0.0,
            join,
        }
    }

    #[test]
    fn words_join_with_spaces() {
        let mut text = String::new();
        append(&mut text, &[word("So", false), word("the", false)]);
        append(&mut text, &[word("plan", false), word("s", true)]);
        assert_eq!(text, "So the plans");
    }

    #[test]
    fn open_words_keep_their_punctuation_until_final() {
        let words =
            |text: &str| -> Vec<Word> { text.split_whitespace().map(|w| word(w, false)).collect() };
        let mut steady = Steady::default();
        let show = |steady: &mut Steady, text: &str| {
            let mut w = words(text);
            steady.partial(&mut w);
            let mut out = String::new();
            append(&mut out, &w);
            out
        };
        assert_eq!(show(&mut steady, "so the plan."), "so the plan.");
        // Only case and punctuation changed: nothing moves.
        assert_eq!(show(&mut steady, "So, the plan is"), "so the plan. is");
        // A different word shows at once.
        assert_eq!(show(&mut steady, "So the plant is"), "so the plant is");
        // Words that became final no longer count.
        steady.commit(2);
        assert_eq!(show(&mut steady, "Plant, is on"), "plant is on");
        steady.commit(9);
        assert_eq!(show(&mut steady, "Next."), "Next.");
    }

    #[test]
    fn downloads_are_verified() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"model").unwrap();
        let packed = gz.finish().unwrap();
        let sum: String = Sha256::digest(&packed)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(unpack(&packed, &sum).unwrap(), b"model");
        assert!(unpack(&packed, ASR.sha256).is_err());
    }

    #[tokio::test]
    async fn a_dictation_never_downloads() {
        let dir = std::env::temp_dir().join(format!("ears-local-{}", std::process::id()));
        let err = Device::default().load(Some(&dir)).await.err().unwrap();
        assert!(err.contains("isn't downloaded"), "{err}");
        assert!(!dir.exists());
        assert!(Device::default().load(None).await.is_err());
    }

    #[tokio::test]
    async fn damaged_models_are_removed() {
        let dir = std::env::temp_dir().join(format!("ears-damaged-{}", std::process::id()));
        let models = models_dir(Some(&dir)).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        for file in [&ASR, &VAD] {
            std::fs::write(models.join(file.name), b"junk").unwrap();
        }
        assert!(Device::default().load(Some(&dir)).await.is_err());
        assert!(!models.join(ASR.name).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_dictation_waits_while_the_models_load() {
        let dir = std::env::temp_dir().join(format!("ears-loading-{}", std::process::id()));
        let models = models_dir(Some(&dir)).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        for file in [&ASR, &VAD] {
            std::fs::write(models.join(file.name), b"junk").unwrap();
        }
        // The app is loading them, as it does when it starts.
        let device = Device::default();
        let busy = device.busy.lock().await;
        let (result, ()) = futures_util::future::join(device.load(Some(&dir)), async {
            tokio::task::yield_now().await;
            drop(busy);
        })
        .await;
        let err = result.err().unwrap();
        assert!(err.contains("Couldn't load"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();

        // A download can take minutes: that isn't waited for.
        let _busy = device.busy.lock().await;
        let err = device.load(Some(&dir)).await.err().unwrap();
        assert!(err.contains("isn't ready yet"), "{err}");
    }
}
