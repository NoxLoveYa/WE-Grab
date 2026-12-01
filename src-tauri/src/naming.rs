//! Output file names: `<wallpaper-title>_M<n>_<timestamp>.<ext>`, safe on Windows.

use std::path::{Path, PathBuf};

const MAX_TITLE_CHARS: usize = 80;
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_forbidden(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() || c.is_whitespace()
}

fn trim_edges(s: &str) -> &str {
    s.trim_matches(|c: char| c == '-' || c == '.' || c == ' ')
}

/// A title as a file-name part: forbidden characters and whitespace become `-`, repeats collapse, the edges are
/// trimmed, the length is capped at 80 characters and reserved device names get a `_` prefix.
pub fn sanitize(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    for c in title.chars() {
        let c = if is_forbidden(c) { '-' } else { c };
        // collapse runs of '-' and of '_'
        if (c == '-' || c == '_') && out.ends_with(c) {
            continue;
        }
        out.push(c);
    }
    let mut s = trim_edges(&out).to_string();
    if let Some((i, _)) = s.char_indices().nth(MAX_TITLE_CHARS) {
        s.truncate(i);
        s = trim_edges(&s).to_string();
    }
    if s.is_empty() {
        s = "wallpaper".to_string();
    }
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&s)) {
        s.insert(0, '_');
    }
    s
}

/// `{title}_M{index}_{ts}`, the title sanitized.
pub fn file_stem(title: &str, monitor_index: u32, ts: &str) -> String {
    format!("{}_M{monitor_index}_{ts}", sanitize(title))
}

/// `stem.ext`, or `stem-2.ext`, `stem-3.ext` … the first that doesn't exist in `dir`.
pub fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2u32..)
        .map(|n| dir.join(format!("{stem}-{n}.{ext}")))
        .find(|p| !p.exists())
        .expect("an unused name exists")
}

/// The in-progress name next to a final path: `name.ext` → `name.partial.ext`.
pub fn partial_of(final_path: &Path) -> PathBuf {
    let stem = final_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = final_path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    final_path.with_file_name(format!("{stem}.partial.{ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_replaces_and_collapses() {
        assert_eq!(sanitize("Miku: Monitoring?"), "Miku-Monitoring");
        assert_eq!(sanitize("a/b\\c|d*e<f>g\"h"), "a-b-c-d-e-f-g-h");
        assert_eq!(sanitize("tab\there\nnew"), "tab-here-new");
        assert_eq!(sanitize("a___b"), "a_b");
        assert_eq!(sanitize("--.. name ..--"), "name");
        assert_eq!(sanitize("日本語 タイトル"), "日本語-タイトル");
    }

    #[test]
    fn sanitize_handles_empty_and_reserved() {
        assert_eq!(sanitize("   "), "wallpaper");
        assert_eq!(sanitize(""), "wallpaper");
        assert_eq!(sanitize("???"), "wallpaper");
        assert_eq!(sanitize("CON"), "_CON");
        assert_eq!(sanitize("lpt1"), "_lpt1");
        assert_eq!(sanitize("console"), "console");
    }

    #[test]
    fn sanitize_truncates_on_a_char_boundary() {
        let long = "🌸".repeat(120);
        let s = sanitize(&long);
        assert_eq!(s.chars().count(), 80);
        assert!(s.chars().all(|c| c == '🌸'));
        // the cut must not leave a trailing separator
        let spaced = format!("{} tail", "x".repeat(79));
        assert_eq!(sanitize(&spaced), "x".repeat(79));
    }

    #[test]
    fn stem_has_title_monitor_and_timestamp() {
        assert_eq!(file_stem("Miku: Monitoring?", 2, "20261201-142233"), "Miku-Monitoring_M2_20261201-142233");
    }

    #[test]
    fn unique_adds_a_counter() {
        let dir = std::env::temp_dir().join(format!("wegrab-naming-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique(&dir, "clip", "mp4"), dir.join("clip.mp4"));
        std::fs::write(dir.join("clip.mp4"), b"x").unwrap();
        assert_eq!(unique(&dir, "clip", "mp4"), dir.join("clip-2.mp4"));
        std::fs::write(dir.join("clip-2.mp4"), b"x").unwrap();
        assert_eq!(unique(&dir, "clip", "mp4"), dir.join("clip-3.mp4"));
        assert_eq!(unique(&dir, "clip", "gif"), dir.join("clip.gif"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn partial_name_keeps_the_extension() {
        assert_eq!(partial_of(Path::new(r"C:\o\a_M1_x.mp4")), Path::new(r"C:\o\a_M1_x.partial.mp4"));
    }
}
