// Batch transcription over the standard OpenAI-compatible
// /v1/audio/transcriptions endpoint, and the resampling it needs.

use anyhow::{anyhow, Result};
use reqwest::multipart;
use rubato::{audioadapter_buffers::direct::InterleavedSlice, Fft, FixedSync, Resampler};
use std::time::Duration;

use crate::http::{http_client, require_certificates, validate_base_url};
use crate::session::ApiConfig;

pub(crate) const TARGET_RATE: u32 = 16000;

fn encode_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let num_samples = samples.len() as u32;
    let data_len = num_samples * 2;
    let file_len = 36 + data_len;

    let mut buf = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&file_len.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf
}

/// Transcribe 16 kHz mono audio where the settings say: on this device, or
/// with the server.
pub(crate) async fn transcribe(
    samples_16k: Vec<f32>,
    config: &ApiConfig,
    timeout: Option<Duration>,
) -> Result<String> {
    match &config.device {
        // No timeout: it can't hang on a network, only take longer on a
        // slow machine.
        Some(models) => {
            let models = models.clone();
            tokio::task::spawn_blocking(move || crate::local::transcribe(&models, &samples_16k))
                .await
                .map_err(|e| anyhow!("transcription stopped: {e}"))?
        }
        None => transcribe_wav(&samples_16k, config, timeout).await,
    }
}

async fn transcribe_wav(
    samples_16k: &[f32],
    config: &ApiConfig,
    timeout: Option<Duration>,
) -> Result<String> {
    validate_base_url(&config.base_url).map_err(|e| anyhow!(e))?;
    require_certificates(&config.base_url).map_err(|e| anyhow!(e))?;

    let wav = encode_wav(samples_16k, TARGET_RATE);
    let part = multipart::Part::bytes(wav)
        .file_name("audio.wav")
        .mime_str("audio/wav")?;
    let mut form = multipart::Form::new()
        .part("file", part)
        .text("model", config.model.clone());
    if let Some(lang) = &config.language {
        form = form.text("language", lang.clone());
    }

    let mut req = http_client()
        .post(format!("{}/audio/transcriptions", config.base_url))
        .bearer_auth(&config.api_key)
        .multipart(form);
    if let Some(t) = timeout {
        req = req.timeout(t);
    }
    let resp = req.send().await?.error_for_status()?;

    let json: serde_json::Value = resp.json().await?;
    let text = json["text"]
        .as_str()
        .ok_or_else(|| anyhow!("the server's answer has no transcript"))?;
    Ok(text.trim().to_string())
}

/// Why [`transcribe`] failed, without the details of the request.
pub fn reason(e: &anyhow::Error) -> String {
    match e.downcast_ref::<reqwest::Error>() {
        Some(e) if e.is_timeout() => "the server did not answer in time".into(),
        Some(e) if e.is_decode() => "the server's answer has no transcript".into(),
        Some(e) => e.status().map_or("can't reach the server".into(), |code| {
            format!("the server answered {code}")
        }),
        None => e.to_string(),
    }
}

pub(crate) fn resample_to_16k(samples: Vec<f32>, from_rate: u32) -> Result<Vec<f32>> {
    if from_rate == TARGET_RATE || samples.is_empty() {
        return Ok(samples);
    }

    let chunk_size = 1024usize;
    let channels = 1usize;
    let n = samples.len();

    let mut resampler = Fft::<f32>::new(
        from_rate as usize,
        TARGET_RATE as usize,
        chunk_size,
        channels,
        FixedSync::Input,
    )
    .map_err(|e| anyhow!("failed to create resampler: {e}"))?;

    let needed = resampler.process_all_needed_output_len(n);
    let mut outdata = vec![0.0f32; needed];

    let input = InterleavedSlice::new(&samples, channels, n)
        .map_err(|e| anyhow!("input adapter error: {e}"))?;
    let mut output = InterleavedSlice::new_mut(&mut outdata, channels, needed)
        .map_err(|e| anyhow!("output adapter error: {e}"))?;

    let (_in, nout) = resampler
        .process_all_into_buffer(&input, &mut output, n, None)
        .map_err(|e| anyhow!("resampling failed: {e}"))?;

    outdata.truncate(nout);
    Ok(outdata)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_and_samples() {
        let wav = encode_wav(&[0.0, 1.0, -1.0, 2.0], 16000);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 8);
        let samples: Vec<i16> = wav[44..]
            .chunks(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(samples, vec![0, 32767, -32767, 32767]);
    }

    #[test]
    fn resampling_16k_is_passthrough() {
        let s = vec![0.1, 0.2, 0.3];
        assert_eq!(resample_to_16k(s.clone(), 16000).unwrap(), s);
    }

    #[tokio::test]
    async fn an_answer_without_text_is_an_error() {
        use crate::http::test_server::answering;
        let config = crate::session::Session::fake_config;
        let failed = config(answering(r#"{"error":{"message":"overloaded"}}"#));
        assert!(transcribe(vec![0.0; 160], &failed, None).await.is_err());
        let silent = config(answering(r#"{"text":""}"#));
        assert_eq!(transcribe(vec![0.0; 160], &silent, None).await.unwrap(), "");
    }
}
