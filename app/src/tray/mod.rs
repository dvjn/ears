// The tray icon and its menu: ksni (D-Bus StatusNotifierItem) on Linux,
// tray-icon on macOS and Windows. Clicks come back as `TrayMsg`s over a
// channel that a task on GPUI's main thread drains.

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(not(target_os = "linux"), path = "other.rs")]
mod imp;

pub use imp::Tray;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMsg {
    Toggle,
    Show,
    Quit,
}

pub const IDLE_TOOLTIP: &str = "ears - click to record";
pub const RECORDING_TOOLTIP: &str = "ears - recording (click to stop)";
pub const NO_RESULT: &str = "No transcription yet";

pub fn start_stop_label(recording: bool) -> &'static str {
    if recording {
        "Stop Recording"
    } else {
        "Start Recording"
    }
}

/// The tray menu's preview of the latest result.
pub fn last_result_label(text: &str) -> String {
    let preview: String = text.chars().take(50).collect();
    if text.chars().count() > 50 {
        format!("{preview}...")
    } else {
        preview
    }
}

/// RGBA pixels of a tray PNG.
#[allow(dead_code)] // not every platform's tray decodes the PNGs itself
pub fn decode_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .expect("tray png");
    let mut buf = vec![0; reader.output_buffer_size().expect("tray png size")];
    let info = reader.next_frame(&mut buf).expect("tray png frame");
    assert_eq!(
        info.color_type,
        png::ColorType::Rgba,
        "tray png must be RGBA"
    );
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(start_stop_label(true), "Stop Recording");
        assert_eq!(last_result_label("short"), "short");
        let long = "x".repeat(51);
        assert_eq!(last_result_label(&long), format!("{}...", "x".repeat(50)));
    }

    #[test]
    fn tray_icons_decode() {
        let (w, h, px) = decode_png(include_bytes!("../../icons-tray/idle.png"));
        assert_eq!(px.len(), (w * h * 4) as usize);
    }
}
