//! Format detection and structured parsers for the desktop file viewer:
//! images (PNG/JPEG/GIF/WebP/BMP/ICO/SVG), Markdown, Mermaid diagrams,
//! CSV/TSV tables, Pretty JSON, and binary hex previews.

use agenthost_proto::guess_mime;

/// How a file can be presented in the viewer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileFormat {
    #[default]
    Code,
    Image { svg: bool },
    Markdown,
    Mermaid,
    Csv { delimiter: u8 },
    Json,
    Binary,
}

/// Active view mode for formats that support both a rich presentation and raw source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    #[default]
    Preview,
    Source,
}

impl FileFormat {
    /// Whether this format has a meaningful Preview / Source toggle.
    pub fn has_toggle(self) -> bool {
        matches!(
            self,
            FileFormat::Image { svg: true }
                | FileFormat::Markdown
                | FileFormat::Mermaid
                | FileFormat::Csv { .. }
                | FileFormat::Json
                | FileFormat::Binary
        )
    }

    /// Labels for `(Preview, Source)` mode buttons when [`Self::has_toggle`] is true.
    pub fn mode_labels(self) -> (&'static str, &'static str) {
        match self {
            FileFormat::Image { svg: true } => ("Preview", "Source"),
            FileFormat::Markdown => ("Preview", "Source"),
            FileFormat::Mermaid => ("Diagram", "Source"),
            FileFormat::Csv { .. } => ("Table", "Source"),
            FileFormat::Json => ("Pretty", "Raw"),
            FileFormat::Binary => ("Info", "Hex"),
            _ => ("Preview", "Source"),
        }
    }

    /// Short uppercase format label for the metadata strip.
    pub fn badge(self, path: &str) -> &'static str {
        match self {
            FileFormat::Image { svg: true } => "SVG",
            FileFormat::Image { svg: false } => match ext_lower(path).as_str() {
                "png" => "PNG",
                "jpg" | "jpeg" => "JPEG",
                "gif" => "GIF",
                "webp" => "WebP",
                "bmp" => "BMP",
                "ico" | "cur" => "ICO",
                _ => "Image",
            },
            FileFormat::Markdown => "Markdown",
            FileFormat::Mermaid => "Mermaid",
            FileFormat::Csv { delimiter: b'\t' } => "TSV",
            FileFormat::Csv { .. } => "CSV",
            FileFormat::Json => "JSON",
            FileFormat::Binary => "Binary",
            FileFormat::Code => "Code",
        }
    }
}

pub fn ext_lower(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Whether the desktop viewer decodes this raster image format natively in Rune.
pub fn is_raster_image_mime(mime: &str) -> bool {
    matches!(
        mime,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/x-icon"
            | "image/vnd.microsoft.icon"
    )
}

/// Whether `path` looks like a raster image that should load raw bytes via `session.file_read_bytes`.
pub fn is_raster_image_path(path: &str) -> bool {
    is_raster_image_mime(guess_mime(path))
}

/// Detect the best viewer format from the path, optional MIME, and whether the payload is binary.
pub fn detect_format(path: &str, mime: Option<&str>, binary: bool) -> FileFormat {
    let m = mime.filter(|x| !x.is_empty() && *x != "application/octet-stream").unwrap_or_else(|| guess_mime(path));
    if is_raster_image_mime(m) {
        return FileFormat::Image { svg: false };
    }
    let ext = ext_lower(path);
    if !binary {
        match ext.as_str() {
            "svg" => return FileFormat::Image { svg: true },
            "md" | "markdown" | "mdx" => return FileFormat::Markdown,
            "mmd" | "mermaid" => return FileFormat::Mermaid,
            "csv" => return FileFormat::Csv { delimiter: b',' },
            "tsv" => return FileFormat::Csv { delimiter: b'\t' },
            "json" => return FileFormat::Json,
            _ => {}
        }
        if m == "image/svg+xml" {
            return FileFormat::Image { svg: true };
        }
    }
    if binary {
        FileFormat::Binary
    } else {
        FileFormat::Code
    }
}

// ---- Pretty JSON -------------------------------------------------------------------------

/// Pretty-print valid JSON with 2-space indentation. Returns `None` if `raw` is not valid JSON.
pub fn pretty_json(raw: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    serde_json::to_string_pretty(&v).ok()
}

/// Heuristic: minified JSON typically has very few lines relative to its size (or one long line).
pub fn looks_minified_json(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.len() < 80 {
        return false;
    }
    let lines = trimmed.lines().take(5).count();
    lines <= 2 || trimmed.lines().next().is_some_and(|l| l.len() > 240)
}

// ---- CSV / TSV parser (RFC 4180) ---------------------------------------------------------

/// Maximum rows parsed into the interactive CSV/TSV table view (source view shows everything).
pub const CSV_MAX_ROWS: usize = 5_000;
/// Maximum columns parsed into the table view.
pub const CSV_MAX_COLS: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CsvTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Suggested column width in points, computed from header + sample cells.
    pub col_widths: Vec<f32>,
    /// True if the file had more than [`CSV_MAX_ROWS`] rows.
    pub truncated_rows: bool,
}

/// Parse RFC-4180 CSV or TSV into headers + data rows, handling quoted fields and `""` escapes.
pub fn parse_csv(src: &str, delimiter: u8) -> CsvTable {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut truncated_rows = false;
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;

    // Strip UTF-8 BOM if present.
    if src.starts_with('\u{feff}') {
        i = '\u{feff}'.len_utf8();
    }

    while i < n {
        if records.len() > CSV_MAX_ROWS {
            truncated_rows = true;
            break;
        }
        let mut row: Vec<String> = Vec::new();
        loop {
            if i >= n {
                row.push(String::new());
                break;
            }
            if bytes[i] == b'"' {
                i += 1;
                let mut cell = String::new();
                while i < n {
                    if bytes[i] == b'"' {
                        if i + 1 < n && bytes[i + 1] == b'"' {
                            cell.push('"');
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    } else {
                        let start = i;
                        while i < n && bytes[i] != b'"' {
                            i += 1;
                        }
                        cell.push_str(&src[start..i]);
                    }
                }
                // Consume any trailing whitespace before delimiter/newline.
                while i < n && bytes[i] != delimiter && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                if row.len() < CSV_MAX_COLS {
                    row.push(cell);
                }
            } else {
                let start = i;
                while i < n && bytes[i] != delimiter && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                if row.len() < CSV_MAX_COLS {
                    row.push(src[start..i].to_string());
                }
            }

            if i < n && bytes[i] == delimiter {
                i += 1;
                continue;
            }
            if i < n && bytes[i] == b'\r' {
                i += 1;
            }
            if i < n && bytes[i] == b'\n' {
                i += 1;
            }
            break;
        }
        // Skip a solitary trailing blank line at EOF.
        if i >= n && row.len() == 1 && row[0].is_empty() && !records.is_empty() {
            break;
        }
        records.push(row);
    }

    if records.is_empty() {
        return CsvTable::default();
    }

    let mut headers = records.remove(0);
    let max_cols = records.iter().map(Vec::len).fold(headers.len(), usize::max).min(CSV_MAX_COLS);
    while headers.len() < max_cols {
        headers.push(format!("Col {}", headers.len() + 1));
    }
    for r in &mut records {
        r.resize(max_cols, String::new());
    }

    let mut col_widths = Vec::with_capacity(max_cols);
    for col_idx in 0..max_cols {
        let mut max_chars = headers[col_idx].chars().count();
        for r in records.iter().take(200) {
            let len = r[col_idx].lines().next().unwrap_or("").chars().count();
            max_chars = max_chars.max(len);
        }
        let px = ((max_chars.clamp(4, 34) as f32) * 8.2 + 22.0).clamp(72.0, 290.0);
        col_widths.push(px);
    }

    CsvTable {
        headers,
        rows: records,
        col_widths,
        truncated_rows,
    }
}

// ---- Hex dump for arbitrary binaries -----------------------------------------------------

/// Maximum raw bytes shown in the binary hex preview.
pub const HEX_PREVIEW_BYTES: usize = 4096;

/// Classic 16-bytes-per-row hex + ASCII dump (`00000000  89 50 4e 47 ...  |.PNG...|`).
pub fn format_hex_dump(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let slice = &bytes[..bytes.len().min(HEX_PREVIEW_BYTES)];
    let mut out = String::with_capacity(slice.len() * 5);
    for (row_idx, chunk) in slice.chunks(16).enumerate() {
        let offset = row_idx * 16;
        let _ = write!(out, "{offset:08x}  ");
        for i in 0..16 {
            if i == 8 {
                out.push(' ');
            }
            if let Some(b) = chunk.get(i) {
                let _ = write!(out, "{b:02x} ");
            } else {
                out.push_str("   ");
            }
        }
        out.push_str(" |");
        for &b in chunk {
            let ch = if (0x20..=0x7e).contains(&b) { b as char } else { '.' };
            out.push(ch);
        }
        out.push('|');
        if (row_idx + 1) * 16 < slice.len() {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_formats() {
        assert_eq!(detect_format("logo.png", None, true), FileFormat::Image { svg: false });
        assert_eq!(detect_format("icon.ico", None, true), FileFormat::Image { svg: false });
        assert_eq!(detect_format("hero.BMP", None, true), FileFormat::Image { svg: false });
        assert_eq!(detect_format("mark.svg", None, false), FileFormat::Image { svg: true });
        assert_eq!(detect_format("README.md", None, false), FileFormat::Markdown);
        assert_eq!(detect_format("flow.mmd", None, false), FileFormat::Mermaid);
        assert_eq!(detect_format("data.csv", None, false), FileFormat::Csv { delimiter: b',' });
        assert_eq!(detect_format("data.tsv", None, false), FileFormat::Csv { delimiter: b'\t' });
        assert_eq!(detect_format("package.json", None, false), FileFormat::Json);
        assert_eq!(detect_format("archive.zip", None, true), FileFormat::Binary);
        assert_eq!(detect_format("main.rs", None, false), FileFormat::Code);
    }

    #[test]
    fn parses_rfc4180_csv_with_quotes_and_commas() {
        let src = "name,note,count\n\"Alice, B.\",\"He said \"\"hi\"\"\",42\nBob,plain,7\n";
        let tbl = parse_csv(src, b',');
        assert_eq!(tbl.headers, ["name", "note", "count"]);
        assert_eq!(tbl.rows.len(), 2);
        assert_eq!(tbl.rows[0], ["Alice, B.", "He said \"hi\"", "42"]);
        assert_eq!(tbl.rows[1], ["Bob", "plain", "7"]);
        assert!(!tbl.truncated_rows);
    }

    #[test]
    fn pretty_prints_and_detects_minified_json() {
        let mini = r#"{"a":1,"b":[true,false,"hello world"],"c":{"nested":"value","more":"items","extra":"padding here"}}"#;
        assert!(looks_minified_json(mini));
        let pretty = pretty_json(mini).unwrap();
        assert!(pretty.contains("\n  \"a\": 1,"));
        assert!(!looks_minified_json(&pretty));
        assert!(pretty_json("{not json").is_none());
    }

    #[test]
    fn formats_hex_dump_cleanly() {
        let hex = format_hex_dump(b"\x89PNG\r\n\x1a\nhello!");
        assert!(hex.starts_with("00000000  89 50 4e 47 0d 0a 1a 0a  68 65 6c 6c 6f 21"));
        assert!(hex.ends_with("|.PNG....hello!|"));
    }
}
