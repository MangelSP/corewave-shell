//! Document text extraction with origin references (file, format, pages).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::detect::FileMetadata;

const TOOL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedDocument {
    pub text: String,
    pub pages: Option<u32>,
    pub needs_ocr: bool,
    pub warnings: Vec<String>,
}

/// Extracts readable text from a document file without mutating it.
pub async fn extract_document(
    path: &Path,
    meta: &FileMetadata,
) -> Result<ExtractedDocument, String> {
    match meta.format {
        "text" | "markdown" | "json" | "csv" | "xml" | "code" | "log" => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
            Ok(ExtractedDocument {
                text,
                pages: None,
                needs_ocr: false,
                warnings: Vec::new(),
            })
        }
        "pdf" => extract_pdf(path).await,
        "docx" => extract_docx(path).await,
        other => Err(format!("unsupported document format `{other}`")),
    }
}

async fn extract_pdf(path: &Path) -> Result<ExtractedDocument, String> {
    let mut cmd = Command::new("pdftotext");
    cmd.arg("-layout")
        .arg(path)
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match tokio::time::timeout(TOOL_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(_)) => {
            return Ok(ExtractedDocument {
                text: String::new(),
                pages: None,
                needs_ocr: true,
                warnings: vec![
                    "pdftotext failed on this PDF; it may be scanned or image-only (OCR needed)."
                        .to_owned(),
                ],
            });
        }
        Ok(Err(_)) => {
            return Ok(ExtractedDocument {
                text: String::new(),
                pages: None,
                needs_ocr: true,
                warnings: vec![
                    "`pdftotext` is not installed; PDF text extraction unavailable.".to_owned(),
                ],
            });
        }
        Err(_) => return Err("`pdftotext` timed out".to_owned()),
    };

    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let needs_ocr = text.is_empty();
    let warnings = if needs_ocr {
        vec!["No embedded text found in PDF (likely scanned pages; OCR needed).".to_owned()]
    } else {
        Vec::new()
    };
    Ok(ExtractedDocument {
        text,
        pages: None,
        needs_ocr,
        warnings,
    })
}

async fn extract_docx(path: &Path) -> Result<ExtractedDocument, String> {
    let mut cmd = Command::new("unzip");
    cmd.arg("-p")
        .arg(path)
        .arg("word/document.xml")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = tokio::time::timeout(TOOL_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "`unzip` timed out reading DOCX".to_owned())?
        .map_err(|e| format!("could not run `unzip` for DOCX: {e}"))?;

    if !output.status.success() {
        return Err("could not extract `word/document.xml` from DOCX".to_owned());
    }

    let xml = String::from_utf8_lossy(&output.stdout);
    let text = strip_xml_tags(&xml);
    Ok(ExtractedDocument {
        text,
        pages: None,
        needs_ocr: false,
        warnings: Vec::new(),
    })
}

fn strip_xml_tags(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len() / 2);
    let mut in_tag = false;
    for ch in xml.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !out.ends_with(['\n', ' ']) && !out.is_empty() {
                    out.push(' ');
                }
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::detect::detect_file;

    #[tokio::test]
    async fn extracts_utf8_code_and_markdown() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.md");
        std::fs::write(&file, "# Title\nHello world").unwrap();
        let meta = detect_file(&file).unwrap();

        let extracted = extract_document(&file, &meta).await.unwrap();
        assert_eq!(extracted.text, "# Title\nHello world");
        assert!(!extracted.needs_ocr);
    }

    #[test]
    fn strips_docx_xml_tags_cleanly() {
        let xml = "<w:document><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:p><w:r><w:t>DOCX</w:t></w:r></w:p></w:body></w:document>";
        assert_eq!(strip_xml_tags(xml), "Hello DOCX");
    }
}
