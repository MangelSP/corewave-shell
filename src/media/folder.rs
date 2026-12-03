//! Safe folder inventory respecting `.gitignore`, `.cwshignore`, and secret exclusions.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use super::security::is_secret_path;

const MAX_LISTED_FILES: usize = 200;
const DEFAULT_EXCLUDES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "build",
    "dist",
    ".venv",
    "vendor",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderEntry {
    pub relative_path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderInventory {
    pub root: PathBuf,
    pub total_dirs: usize,
    pub total_files: usize,
    pub total_bytes: u64,
    pub extensions: BTreeMap<String, usize>,
    pub files: Vec<FolderEntry>,
    pub skipped_count: usize,
}

impl FolderInventory {
    pub fn format_summary(&self) -> String {
        let mut out = format!(
            "Folder: {}\nFiles: {} (showing {}), Dirs: {}, Total bytes: {}, Skipped: {}\n",
            self.root.display(),
            self.total_files,
            self.files.len(),
            self.total_dirs,
            self.total_bytes,
            self.skipped_count
        );
        if !self.extensions.is_empty() {
            let exts: Vec<String> = self
                .extensions
                .iter()
                .map(|(ext, count)| format!("{ext}:{count}"))
                .collect();
            out.push_str(&format!("Extensions: {}\n", exts.join(", ")));
        }
        for entry in &self.files {
            out.push_str(&format!(
                "  - {} ({} B)\n",
                entry.relative_path, entry.size_bytes
            ));
        }
        out
    }
}

/// Scans `root` safely without following symlinks outside `root` or reading secrets.
pub fn scan_folder(root: &Path) -> Result<FolderInventory, String> {
    let canonical_root = root
        .canonicalize()
        .map_err(|e| format!("cannot resolve folder `{}`: {e}", root.display()))?;
    if !canonical_root.is_dir() {
        return Err(format!("`{}` is not a directory", root.display()));
    }

    let mut ignores = HashSet::new();
    load_ignore_file(&canonical_root.join(".gitignore"), &mut ignores);
    load_ignore_file(&canonical_root.join(".cwshignore"), &mut ignores);

    let mut inv = FolderInventory {
        root: canonical_root.clone(),
        total_dirs: 0,
        total_files: 0,
        total_bytes: 0,
        extensions: BTreeMap::new(),
        files: Vec::new(),
        skipped_count: 0,
    };

    walk(&canonical_root, &canonical_root, &ignores, &mut inv)?;
    Ok(inv)
}

fn load_ignore_file(path: &Path, ignores: &mut HashSet<String>) {
    let Ok(content) = std::fs::read_to_string(path) else {
        return;
    };
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        ignores.insert(trimmed.trim_end_matches('/').to_owned());
    }
}

fn walk(
    root: &Path,
    dir: &Path,
    ignores: &HashSet<String>,
    inv: &mut FolderInventory,
) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if DEFAULT_EXCLUDES.contains(&name) || ignores.contains(name) || is_secret_path(&path) {
            inv.skipped_count += 1;
            continue;
        }

        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                inv.skipped_count += 1;
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            // Never follow symlinks escaping root.
            let Ok(target) = path.canonicalize() else {
                inv.skipped_count += 1;
                continue;
            };
            if !target.starts_with(root) {
                inv.skipped_count += 1;
                continue;
            }
        }

        if meta.is_dir() {
            inv.total_dirs += 1;
            walk(root, &path, ignores, inv)?;
        } else if meta.is_file() {
            inv.total_files += 1;
            inv.total_bytes = inv.total_bytes.saturating_add(meta.len());
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("(none)")
                .to_ascii_lowercase();
            *inv.extensions.entry(ext).or_default() += 1;

            if inv.files.len() < MAX_LISTED_FILES {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                inv.files.push(FolderEntry {
                    relative_path: rel,
                    size_bytes: meta.len(),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_defaults_cwshignore_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("node_modules")).unwrap();
        std::fs::write(dir.path().join("node_modules/pkg.js"), "x").unwrap();
        std::fs::write(dir.path().join(".env"), "SECRET=1").unwrap();
        std::fs::write(dir.path().join(".cwshignore"), "ignored.log\n").unwrap();
        std::fs::write(dir.path().join("ignored.log"), "noise").unwrap();
        std::fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();

        let inv = scan_folder(dir.path()).unwrap();
        let names: Vec<&str> = inv.files.iter().map(|f| f.relative_path.as_str()).collect();
        assert!(names.contains(&"main.rs"));
        assert!(!names.contains(&".env"));
        assert!(!names.contains(&"ignored.log"));
        assert!(inv.skipped_count >= 3);
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlinks_escaping_folder() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("outside.txt");
        std::fs::write(&outside_file, "secret").unwrap();
        std::os::unix::fs::symlink(&outside_file, dir.path().join("escape.txt")).unwrap();
        std::fs::write(dir.path().join("ok.txt"), "ok").unwrap();

        let inv = scan_folder(dir.path()).unwrap();
        assert_eq!(inv.total_files, 1);
        assert_eq!(inv.files[0].relative_path, "ok.txt");
    }
}
