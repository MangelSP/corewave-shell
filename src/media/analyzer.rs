//! Read-only Component Analyzer & installation proposal for `/media setup`.
//!
//! Never installs anything automatically, never uses `sudo`, and never mutates
//! PATH or system drivers.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentStatus {
    Installed,
    Missing,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecommendationTier {
    Lightweight,
    Balanced,
    HighPerformance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentReport {
    pub name: &'static str,
    pub purpose: &'static str,
    pub status: ComponentStatus,
    pub version: Option<String>,
    pub tier: RecommendationTier,
    pub recommended: bool,
    pub install_hint: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentReport {
    pub os: &'static str,
    pub arch: &'static str,
    pub cpu_cores: usize,
    pub components: Vec<ComponentReport>,
}

impl EnvironmentReport {
    pub fn format_report(&self) -> String {
        let mut out = format!(
            "COMPONENT ANALYSIS REPORT\nOS: {} ({}) · CPU cores: {}\n\n",
            self.os, self.arch, self.cpu_cores
        );
        for c in &self.components {
            let state = match (&c.status, &c.version) {
                (ComponentStatus::Installed, Some(v)) => format!("Installed ({v})"),
                (ComponentStatus::Installed, None) => "Installed".to_owned(),
                (ComponentStatus::Missing, _) => {
                    if c.recommended {
                        "Missing (Recommended)".to_owned()
                    } else {
                        "Missing (Optional)".to_owned()
                    }
                }
            };
            out.push_str(&format!("- {:<12} {:<26} {}\n", c.name, state, c.purpose));
            if c.status == ComponentStatus::Missing && c.recommended {
                out.push_str(&format!("  Install (manual consent): {}\n", c.install_hint));
            }
        }
        out.push_str(
            "\nNote: cwsh never installs multimedia tools without your explicit approval.",
        );
        out
    }
}

/// Runs a read-only inspection of the host environment and `PATH`.
pub async fn analyze() -> EnvironmentReport {
    let path_var = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = env::split_paths(&path_var).collect();
    analyze_in(&dirs).await
}

pub async fn analyze_in(search_dirs: &[PathBuf]) -> EnvironmentReport {
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    let specs: [(&str, &str, &str, RecommendationTier, bool, &str); 4] = [
        (
            "tesseract",
            "Local CPU OCR for images and scanned PDFs",
            "--version",
            RecommendationTier::Lightweight,
            true,
            install_cmd("tesseract"),
        ),
        (
            "ffmpeg",
            "Video frame extraction and media conversion",
            "-version",
            RecommendationTier::Balanced,
            true,
            install_cmd("ffmpeg"),
        ),
        (
            "ffprobe",
            "Video metadata (duration, resolution, codec)",
            "-version",
            RecommendationTier::Balanced,
            true,
            install_cmd("ffmpeg"),
        ),
        (
            "pdftotext",
            "Fast text extraction from digital PDFs",
            "-v",
            RecommendationTier::Lightweight,
            false,
            install_cmd("poppler"),
        ),
    ];

    let mut components = Vec::with_capacity(specs.len());
    for (name, purpose, ver_flag, tier, recommended, install_hint) in specs {
        let found = find_on_dirs(name, search_dirs);
        let (status, version) = match found {
            Some(bin) => (
                ComponentStatus::Installed,
                probe_version(&bin, ver_flag).await,
            ),
            None => (ComponentStatus::Missing, None),
        };
        components.push(ComponentReport {
            name,
            purpose,
            status,
            version,
            tier,
            recommended,
            install_hint,
        });
    }

    EnvironmentReport {
        os: env::consts::OS,
        arch: env::consts::ARCH,
        cpu_cores,
        components,
    }
}

fn find_on_dirs(binary: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

async fn probe_version(bin: &Path, flag: &str) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(3), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = if out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stderr).into_owned()
    } else {
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    text.lines()
        .next()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
}

fn install_cmd(pkg: &str) -> &'static str {
    match (env::consts::OS, pkg) {
        ("macos", "tesseract") => "brew install tesseract",
        ("macos", "ffmpeg") => "brew install ffmpeg",
        ("macos", "poppler") => "brew install poppler",
        ("linux", "tesseract") => "sudo apt install tesseract-ocr (or distro package manager)",
        ("linux", "ffmpeg") => "sudo apt install ffmpeg (or distro package manager)",
        ("linux", "poppler") => "sudo apt install poppler-utils (or distro package manager)",
        _ => "install via your system package manager",
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[tokio::test]
    async fn reports_installed_and_missing_components_without_mutating() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("tesseract");
        std::fs::write(&fake, "#!/bin/sh\necho 'tesseract 5.4.0'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        let report = analyze_in(&[dir.path().to_path_buf()]).await;
        let tess = report
            .components
            .iter()
            .find(|c| c.name == "tesseract")
            .unwrap();
        assert_eq!(tess.status, ComponentStatus::Installed);
        assert_eq!(tess.version.as_deref(), Some("tesseract 5.4.0"));

        let ffmpeg = report
            .components
            .iter()
            .find(|c| c.name == "ffmpeg")
            .unwrap();
        assert_eq!(ffmpeg.status, ComponentStatus::Missing);

        let formatted = report.format_report();
        assert!(formatted.contains("COMPONENT ANALYSIS REPORT"));
        assert!(formatted.contains("never installs multimedia tools"));
    }
}
