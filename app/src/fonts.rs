// GPUI draws text in the first installed family of a fixed list, and panics
// when none of it is there, as on a desktop set up by hand with only Roboto.
// Then one of the installed fonts is added again under a name GPUI looks for.

use fontdb::{Database, Family, Query, Style};
use gpui_kit::App;

/// The families GPUI falls back to (`TextSystem::new`), under the names the
/// Linux text system looks them up by.
const GPUI_FAMILIES: [&str; 10] = [
    NAME,
    "Lilex",
    "Helvetica",
    "Segoe UI",
    "Ubuntu",
    "Adwaita Sans",
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
];

/// What `.SystemUIFont` stands for.
const NAME: &str = "IBM Plex Sans";

/// Make sure GPUI finds a font. Call it before anything else uses GPUI's text.
pub fn ensure(cx: &App) {
    let installed = cx.text_system().all_font_names();
    if GPUI_FAMILIES
        .iter()
        .any(|f| installed.iter().any(|i| i == f))
    {
        return;
    }
    let mut db = Database::new();
    db.load_system_fonts();
    let Some((family, font)) = stand_in(&db) else {
        eprintln!("fonts: none is installed, and ears can't draw text without one");
        return;
    };
    eprintln!("fonts: using {family}");
    if let Err(err) = cx.text_system().add_fonts(vec![font.into()]) {
        eprintln!("fonts: {err:#}");
    }
}

/// The best installed font for the interface, renamed: the desktop's sans
/// serif, otherwise an upright, regular, proportional one.
fn stand_in(db: &Database) -> Option<(String, Vec<u8>)> {
    let sans = db.query(&Query {
        families: &[Family::SansSerif],
        ..Query::default()
    });
    let mut faces: Vec<_> = db.faces().collect();
    faces.sort_by_key(|f| {
        (
            Some(f.id) != sans,
            f.monospaced,
            f.style != Style::Normal,
            f.weight.0.abs_diff(400),
        )
    });
    faces.into_iter().find_map(|face| {
        let font = db.with_face_data(face.id, |data, index| {
            // GPUI skips a family without an "m", such as an emoji font.
            ttf_parser::Face::parse(data, index)
                .ok()?
                .glyph_index('m')?;
            renamed(data, NAME)
        })??;
        Some((face.families.first()?.0.clone(), font))
    })
}

/// The font with `family` as its only name: a new name table at the end, and
/// the table directory pointing at it. `None` for a font collection.
fn renamed(font: &[u8], family: &str) -> Option<Vec<u8>> {
    const FAMILY: u16 = 1;
    const POSTSCRIPT: u16 = 6;
    let text: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let len = text.len() as u16;
    // Format 0, two records, the text after them; each record: Windows,
    // Unicode, US English, what it names, and where its text is.
    let mut name: Vec<u8> = [0, 2, 6 + 2 * 12]
        .into_iter()
        .chain([3, 1, 0x409, FAMILY, len, 0])
        .chain([3, 1, 0x409, POSTSCRIPT, len, 0])
        .flat_map(u16::to_be_bytes)
        .collect();
    name.extend(text);

    if font.starts_with(b"ttcf") {
        return None;
    }
    let tables = u16::from_be_bytes(font.get(4..6)?.try_into().ok()?) as usize;
    let mut out = font.to_vec();
    out.resize(out.len().next_multiple_of(4), 0);
    let offset = out.len() as u32;
    let record = out
        .get_mut(12..)?
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .take(tables)
        .find(|r| r.starts_with(b"name"))?;
    record[8..12].copy_from_slice(&offset.to_be_bytes());
    record[12..].copy_from_slice(&(name.len() as u32).to_be_bytes());
    out.extend(name);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_font_has_only_the_new_family() {
        // A font of one table, its name table, which is empty.
        let mut font = b"\x00\x01\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00".to_vec();
        font.extend(b"name\x00\x00\x00\x00\x00\x00\x00\x1c\x00\x00\x00\x00");
        let mut db = Database::new();
        db.load_font_data(renamed(&font, NAME).unwrap());
        let families: Vec<_> = db.faces().flat_map(|f| &f.families).collect();
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].0, NAME);

        assert!(renamed(b"ttcf", NAME).is_none());
        assert!(renamed(b"junk", NAME).is_none());
    }
}
