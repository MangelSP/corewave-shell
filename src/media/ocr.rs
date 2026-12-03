//! Pluggable local OCR engine, starting with Tesseract OCR as an optional
//! subprocess adapter. Never fabricates text when none is detected.

use std::fmt::Debug;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use tokio::process::Command;

const OCR_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrResult {
    pub text: String,
    pub no_text_detected: bool,
    pub warnings: Vec<String>,
}

#[allow(dead_code)]
#[async_trait]
pub trait OcrEngine: Send + Sync + Debug {
    fn name(&self) -> &'static str;
    async fn extract_text(&self, image_path: &Path, lang: &str) -> Result<OcrResult, String>;
}

#[derive(Debug, Clone)]
pub struct TesseractOcr {
    command: String,
}

impl Default for TesseractOcr {
    fn default() -> Self {
        Self {
            command: "tesseract".to_owned(),
        }
    }
}

impl TesseractOcr {
    #[allow(dead_code)]
    pub fn with_command(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
        }
    }

    #[allow(dead_code)]
    pub async fn list_languages(&self) -> Result<Vec<String>, String> {
        let mut cmd = Command::new(&self.command);
        cmd.arg("--list-langs")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(5), cmd.output())
            .await
            .map_err(|_| "tesseract --list-langs timed out".to_owned())?
            .map_err(|e| format!("could not run `{}`: {e}", self.command))?;
        if !output.status.success() {
            return Err("tesseract --list-langs failed".to_owned());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect())
    }
}

#[async_trait]
impl OcrEngine for TesseractOcr {
    fn name(&self) -> &'static str {
        "tesseract"
    }

    async fn extract_text(&self, image_path: &Path, lang: &str) -> Result<OcrResult, String> {
        let mut cmd = Command::new(&self.command);
        cmd.arg(image_path)
            .arg("stdout")
            .arg("-l")
            .arg(lang)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let output = tokio::time::timeout(OCR_TIMEOUT, cmd.output())
            .await
            .map_err(|_| "tesseract timed out".to_owned())?
            .map_err(|e| format!("could not run `{}`: {e}", self.command))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(format!("tesseract failed: {stderr}"));
        }

        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if text.is_empty() {
            return Ok(OcrResult {
                text,
                no_text_detected: true,
                warnings: vec![
                    "No text was recognized in this image; OCR does not provide visual understanding."
                        .to_owned(),
                ],
            });
        }
        Ok(OcrResult {
            text,
            no_text_detected: false,
            warnings: Vec::new(),
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn fake_tesseract(dir: &Path, body: &str) -> TesseractOcr {
        let path = dir.join("fake-tesseract");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        TesseractOcr::with_command(path.display().to_string())
    }

    #[tokio::test]
    async fn extracts_text_and_passes_language_flag() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("shot.png");
        std::fs::write(&img, b"fake").unwrap();
        let ocr = fake_tesseract(dir.path(), r#"echo "Detected text ($4)""#);

        let result = ocr.extract_text(&img, "spa").await.unwrap();
        assert!(!result.no_text_detected);
        assert_eq!(result.text, "Detected text (spa)");
    }

    #[tokio::test]
    async fn empty_output_marks_no_text_detected_without_fabricating() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("blank.png");
        std::fs::write(&img, b"fake").unwrap();
        let ocr = fake_tesseract(dir.path(), "true");

        let result = ocr.extract_text(&img, "eng").await.unwrap();
        assert!(result.no_text_detected);
        assert!(result.text.is_empty());
        assert!(!result.warnings.is_empty());
    }
}
