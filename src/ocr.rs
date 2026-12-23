//! Læser teksten på telefonens skærm med Windows' egen tekstgenkendelse (dansk, ellers engelsk).

use crate::video::Shot;
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Security::Cryptography::CryptographicBuffer,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// Venstre, top, højre, bund som andel af billedet.
    pub rect: [f64; 4],
}
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub words: Vec<Word>,
}
impl Line {
    pub fn text(&self) -> String {
        self.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }
    pub fn rect(&self) -> [f64; 4] {
        union(&self.words)
    }
}
fn union(words: &[Word]) -> [f64; 4] {
    words.iter().fold([1.0, 1.0, 0.0, 0.0], |r, w| {
        [r[0].min(w.rect[0]), r[1].min(w.rect[1]), r[2].max(w.rect[2]), r[3].max(w.rect[3])]
    })
}

pub fn read(shot: &Shot) -> Result<Vec<Line>, String> {
    let fail = |e: windows::core::Error| format!("Tekstgenkendelse fejlede: {}", e.message());
    // Lille tekst læses bedre, når billedet er forstørret.
    let zoom = (2400 / shot.height.max(shot.width)).clamp(1, 3);
    let (w, h) = (shot.width * zoom, shot.height * zoom);
    let scaled;
    let bytes = if zoom == 1 {
        &shot.bgra
    } else {
        let source = image::RgbaImage::from_raw(shot.width, shot.height, shot.bgra.clone()).ok_or("tomt billede")?;
        scaled = image::imageops::resize(&source, w, h, image::imageops::FilterType::Triangle).into_raw();
        &scaled
    };
    let engine = ["da", "en-US", "en-GB"]
        .iter()
        .find_map(|tag| OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&(*tag).into()).ok()?).ok())
        .or_else(|| OcrEngine::TryCreateFromUserProfileLanguages().ok())
        .ok_or("Windows mangler tekstgenkendelse (tilføj dansk under Sprog)")?;
    let result = (|| {
        let buffer = CryptographicBuffer::CreateFromByteArray(bytes)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, w as i32, h as i32)?;
        engine.RecognizeAsync(&bitmap)?.get()
    })()
    .map_err(fail)?;
    let mut lines = vec![];
    for line in result.Lines().map_err(fail)? {
        let mut words = vec![];
        for word in line.Words().map_err(fail)? {
            let r = word.BoundingRect().map_err(fail)?;
            let (x, y) = (r.X as f64 / w as f64, r.Y as f64 / h as f64);
            words.push(Word {
                text: word.Text().map_err(fail)?.to_string(),
                rect: [x, y, x + r.Width as f64 / w as f64, y + r.Height as f64 / h as f64],
            });
        }
        if !words.is_empty() {
            lines.push(Line { words });
        }
    }
    lines.sort_by(|a, b| a.rect()[1].total_cmp(&b.rect()[1]));
    Ok(lines)
}

/// Kun bogstaver og tal, små bogstaver: "Log ind…" og "LOG IND" er det samme.
fn plain(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Steder med teksten. Hele linjer først, så hele ord, så dele af ord.
pub fn find(lines: &[Line], query: &str) -> Vec<[f64; 4]> {
    let query = plain(query);
    if query.is_empty() {
        return vec![];
    }
    let mut hits: Vec<(u8, [f64; 4])> = vec![];
    for line in lines {
        let words: Vec<String> = line.words.iter().map(|w| plain(&w.text)).collect();
        let mut from = 0;
        while from < words.len() {
            let mut joined = String::new();
            let mut found = None;
            for to in from..words.len() {
                joined.push_str(&words[to]);
                if joined == query {
                    let whole = from == 0 && to + 1 == words.len();
                    found = Some((if whole { 0 } else { 1 }, to));
                } else if joined.contains(&query) {
                    // Kun hvis teksten ikke kunne begynde ved et senere ord.
                    let later: String = words[from + 1..=to].concat();
                    if !later.contains(&query) {
                        found = Some((2, to));
                    }
                }
                if found.is_some() || joined.len() > query.len() + 40 {
                    break;
                }
            }
            match found {
                Some((rank, to)) => {
                    hits.push((rank, union(&line.words[from..=to])));
                    from = to + 1;
                }
                None => from += 1,
            }
        }
    }
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(y: f64, words: &[&str]) -> Line {
        let words = words
            .iter()
            .enumerate()
            .map(|(i, t)| Word { text: t.to_string(), rect: [i as f64 * 0.1, y, i as f64 * 0.1 + 0.08, y + 0.02] });
        Line { words: words.collect() }
    }

    #[test]
    fn finds_whole_lines_before_parts() {
        let lines = [line(0.1, &["Log", "ind", "med", "Apple"]), line(0.5, &["Log", "ind"]), line(0.7, &["Blogindlæg"])];
        let hits = find(&lines, "log ind");
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0][1], 0.5);
        assert_eq!(hits[1][1], 0.1);
        assert!((hits[1][2] - 0.18).abs() < 1e-9); // kun de to ord, ikke hele linjen
        assert_eq!(hits[2][1], 0.7);
    }

    #[test]
    fn ignores_case_and_punctuation() {
        assert_eq!(find(&[line(0.2, &["Indstillinger..."])], "indstillinger").len(), 1);
        assert!(find(&[line(0.2, &["Noter"])], "").is_empty());
        assert!(find(&[line(0.2, &["Noter"])], "Kalender").is_empty());
    }

    #[test]
    fn reads_text_from_a_picture() {
        // Tegnet med Windows' egen skrift i tests/tekst.png.
        let img = image::load_from_memory(include_bytes!("../tests/tekst.png")).unwrap().to_rgba8();
        let (width, height) = img.dimensions();
        let mut bgra = img.into_raw();
        bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        let lines = read(&Shot { width, height, bgra }).unwrap();
        let hit = find(&lines, "Skærm og lysstyrke");
        assert_eq!(hit.len(), 1, "{lines:?}");
        assert!((0.38..0.46).contains(&((hit[0][1] + hit[0][3]) / 2.0)), "{hit:?}");
    }
}
