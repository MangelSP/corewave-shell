//! Magic-byte and header content detection (never trusts file extensions alone).

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const SNIFF_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Document,
    Image,
    Video,
    Folder,
    Url,
    Unsupported,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Image => "image",
            Self::Video => "video",
            Self::Folder => "folder",
            Self::Url => "url",
            Self::Unsupported => "unsupported",
        }
    }
}

impl fmt::Display for MediaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMetadata {
    pub kind: MediaKind,
    pub mime: &'static str,
    pub format: &'static str,
    pub size_bytes: u64,
    pub dimensions: Option<(u32, u32)>,
    pub encoding: Option<&'static str>,
}

/// Inspects the actual bytes of `path` to determine its real format.
pub fn detect_file(path: &Path) -> std::io::Result<FileMetadata> {
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        return Ok(FileMetadata {
            kind: MediaKind::Folder,
            mime: "inode/directory",
            format: "folder",
            size_bytes: meta.len(),
            dimensions: None,
            encoding: None,
        });
    }

    let mut file = File::open(path)?;
    let mut buf = vec![0u8; SNIFF_BYTES];
    let n = file.read(&mut buf)?;
    buf.truncate(n);

    Ok(detect_bytes(&buf, meta.len(), path))
}

pub fn detect_bytes(buf: &[u8], size_bytes: u64, path: &Path) -> FileMetadata {
    // Images
    if buf.starts_with(b"\x89PNG\r\n\x1a\n") {
        return FileMetadata {
            kind: MediaKind::Image,
            mime: "image/png",
            format: "png",
            size_bytes,
            dimensions: png_dimensions(buf),
            encoding: None,
        };
    }
    if buf.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return FileMetadata {
            kind: MediaKind::Image,
            mime: "image/jpeg",
            format: "jpeg",
            size_bytes,
            dimensions: None,
            encoding: None,
        };
    }
    if buf.len() >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
        return FileMetadata {
            kind: MediaKind::Image,
            mime: "image/webp",
            format: "webp",
            size_bytes,
            dimensions: None,
            encoding: None,
        };
    }
    if buf.starts_with(b"BM") && buf.len() >= 26 {
        return FileMetadata {
            kind: MediaKind::Image,
            mime: "image/bmp",
            format: "bmp",
            size_bytes,
            dimensions: bmp_dimensions(buf),
            encoding: None,
        };
    }
    if buf.starts_with(b"II*\x00") || buf.starts_with(b"MM\x00*") {
        return FileMetadata {
            kind: MediaKind::Image,
            mime: "image/tiff",
            format: "tiff",
            size_bytes,
            dimensions: None,
            encoding: None,
        };
    }

    // Documents (binary containers)
    if buf.starts_with(b"%PDF-") {
        return FileMetadata {
            kind: MediaKind::Document,
            mime: "application/pdf",
            format: "pdf",
            size_bytes,
            dimensions: None,
            encoding: None,
        };
    }
    if buf.starts_with(b"PK\x03\x04") {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "docx" {
            return FileMetadata {
                kind: MediaKind::Document,
                mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                format: "docx",
                size_bytes,
                dimensions: None,
                encoding: None,
            };
        }
        return FileMetadata {
            kind: MediaKind::Unsupported,
            mime: "application/zip",
            format: "zip",
            size_bytes,
            dimensions: None,
            encoding: None,
        };
    }

    // Videos
    if buf.len() >= 12 && &buf[4..8] == b"ftyp" {
        return FileMetadata {
            kind: MediaKind::Video,
            mime: "video/mp4",
            format: "mp4/mov",
            size_bytes,
            dimensions: None,
            encoding: None,
        };
    }
    if buf.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return FileMetadata {
            kind: MediaKind::Video,
            mime: "video/webm",
            format: "webm/mkv",
            size_bytes,
            dimensions: None,
            encoding: None,
        };
    }

    // Plain UTF-8 text (markdown, code, csv, json, xml, logs)
    if !buf.contains(&0) && std::str::from_utf8(buf).is_ok() {
        let format = match path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("md" | "markdown") => "markdown",
            Some("json") => "json",
            Some("csv") => "csv",
            Some("xml") => "xml",
            Some("log") => "log",
            Some(
                "rs" | "py" | "ts" | "js" | "go" | "java" | "c" | "cpp" | "toml" | "yaml" | "yml",
            ) => "code",
            _ => "text",
        };
        return FileMetadata {
            kind: MediaKind::Document,
            mime: "text/plain",
            format,
            size_bytes,
            dimensions: None,
            encoding: Some("utf-8"),
        };
    }

    FileMetadata {
        kind: MediaKind::Unsupported,
        mime: "application/octet-stream",
        format: "binary",
        size_bytes,
        dimensions: None,
        encoding: None,
    }
}

fn png_dimensions(buf: &[u8]) -> Option<(u32, u32)> {
    if buf.len() < 24 || &buf[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
    let h = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
    Some((w, h))
}

fn bmp_dimensions(buf: &[u8]) -> Option<(u32, u32)> {
    if buf.len() < 26 {
        return None;
    }
    let w = u32::from_le_bytes([buf[18], buf[19], buf[20], buf[21]]);
    let h = i32::from_le_bytes([buf[22], buf[23], buf[24], buf[25]]).unsigned_abs();
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_png_even_with_lying_txt_extension() {
        let mut png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        let meta = detect_bytes(&png, png.len() as u64, Path::new("fake.txt"));
        assert_eq!(meta.kind, MediaKind::Image);
        assert_eq!(meta.mime, "image/png");
        assert_eq!(meta.dimensions, Some((640, 480)));
    }

    #[test]
    fn detects_pdf_video_and_utf8_text() {
        let pdf = detect_bytes(b"%PDF-1.7\n...", 100, Path::new("doc.pdf"));
        assert_eq!(pdf.kind, MediaKind::Document);
        assert_eq!(pdf.format, "pdf");

        let mp4 = detect_bytes(b"\x00\x00\x00\x18ftypisom", 200, Path::new("clip.mp4"));
        assert_eq!(mp4.kind, MediaKind::Video);
        assert_eq!(mp4.mime, "video/mp4");

        let code = detect_bytes(b"fn main() {}\n", 13, Path::new("main.rs"));
        assert_eq!(code.kind, MediaKind::Document);
        assert_eq!(code.format, "code");
        assert_eq!(code.encoding, Some("utf-8"));
    }

    #[test]
    fn rejects_arbitrary_binary() {
        let bin = detect_bytes(&[0x00, 0x01, 0xFF, 0xFE], 4, Path::new("notes.txt"));
        assert_eq!(bin.kind, MediaKind::Unsupported);
    }
}
