//! Plumbing shared by skills and mods: Markdown files the user writes.
//!
//! A directory holds either `<name>/<MAIN>.md` or a plain `<name>.md`. The
//! file may start with a small frontmatter block:
//!
//! ```text
//! ---
//! description: One line shown in the listing
//! ---
//! The body.
//! ```
//!
//! Loading never fails as a whole. A file that cannot be used is skipped and
//! reported in [`Loaded::problems`], so one typo does not hide the rest.
//! Symlinks are not followed and every file is size-limited, because these
//! directories may be filled by something the user downloaded.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Largest file read, in bytes.
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Most entries looked at in one directory.
pub const MAX_ENTRIES: usize = 200;
const MAX_NAME_LEN: usize = 64;

/// What a directory scan found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded<T> {
    pub items: Vec<T>,
    /// Why some entries were skipped, one line each.
    pub problems: Vec<String>,
}

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            problems: Vec::new(),
        }
    }
}

/// One file, split into its frontmatter fields and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub name: String,
    pub path: PathBuf,
    /// Keys are lowercase.
    pub fields: BTreeMap<String, String>,
    pub body: String,
}

/// Lowercase letters, digits, `-` and `_`; starts with a letter or digit.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_NAME_LEN
        && chars
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Reads every usable document in `dir`. `main_file` is the name of the file
/// inside a `<name>/` directory (`SKILL.md`, `MOD.md`).
///
/// A directory that does not exist is not a problem: nothing is installed.
pub fn scan(dir: &Path, main_file: &str) -> Loaded<Document> {
    let mut loaded = Loaded::default();

    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return loaded,
        Err(error) => {
            loaded
                .problems
                .push(format!("cannot read {}: {error}", dir.display()));
            return loaded;
        }
    };

    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    if entries.len() > MAX_ENTRIES {
        loaded.problems.push(format!(
            "{} has more than {MAX_ENTRIES} entries; the rest were ignored",
            dir.display()
        ));
        entries.truncate(MAX_ENTRIES);
    }

    for entry in entries {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            loaded
                .problems
                .push(format!("{file_name}: symlinks are not followed"));
            continue;
        }

        let (name, path) = if kind.is_dir() {
            (file_name.clone(), entry.path().join(main_file))
        } else if kind.is_file() && file_name.ends_with(".md") {
            (file_name.trim_end_matches(".md").to_owned(), entry.path())
        } else {
            continue;
        };

        match read_document(&name, &path, main_file) {
            Ok(document) => {
                if loaded.items.iter().any(|seen| seen.name == document.name) {
                    loaded
                        .problems
                        .push(format!("{name}: there are two with this name"));
                } else {
                    loaded.items.push(document);
                }
            }
            Err(problem) => loaded.problems.push(format!("{name}: {problem}")),
        }
    }
    loaded
}

fn read_document(name: &str, path: &Path, main_file: &str) -> Result<Document, String> {
    if !valid_name(name) {
        return Err(
            "the name must be lowercase letters, digits, `-` or `_` (at most 64)".to_owned(),
        );
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err("symlinks are not followed".to_owned());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("no {main_file} inside"));
        }
        Err(error) => return Err(error.to_string()),
    }

    let text = read_limited(path)?;
    let (fields, body) = parse(&text)?;
    if let Some(declared) = fields.get("name")
        && declared != name
    {
        return Err(format!(
            "its frontmatter says `name: {declared}` but it is installed as `{name}`"
        ));
    }
    Ok(Document {
        name: name.to_owned(),
        path: path.to_path_buf(),
        fields,
        body: body.to_owned(),
    })
}

fn read_limited(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("larger than {} KiB", MAX_FILE_BYTES / 1024));
    }
    String::from_utf8(bytes).map_err(|_| "not valid UTF-8".to_owned())
}

/// Splits optional frontmatter from the body.
pub fn parse(text: &str) -> Result<(BTreeMap<String, String>, &str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut fields = BTreeMap::new();

    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return Ok((fields, ""));
    };
    if first.trim_end() != "---" {
        return Ok((fields, text.trim()));
    }

    let mut offset = first.len();
    for (index, line) in lines.enumerate() {
        offset += line.len();
        let trimmed = line.trim();
        if trimmed == "---" {
            return Ok((fields, text[offset..].trim()));
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            return Err(format!(
                "frontmatter line {} is not `key: value`",
                index + 2
            ));
        };
        fields.insert(key.trim().to_lowercase(), unquote(value.trim()).to_owned());
    }
    Err("the frontmatter is not closed with a `---` line".to_owned())
}

fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

/// The first non-empty line of `body`, shortened: used when a file has no
/// `description`.
pub fn first_line(body: &str) -> String {
    let line = body
        .lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.chars().count() <= 80 {
        return line.to_owned();
    }
    let mut short: String = line.chars().take(79).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, relative: &str, text: &str) {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn names_are_lowercase_and_simple() {
        for good in ["a", "tests-first", "x_1", "0day"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["", "Tests", "-a", "a b", "a/b", "..", "é", &"a".repeat(65)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_file_without_frontmatter_is_all_body() {
        let (fields, body) = parse("\n  Just do it.\n").unwrap();
        assert!(fields.is_empty());
        assert_eq!(body, "Just do it.");
    }

    #[test]
    fn frontmatter_fields_are_read_and_unquoted() {
        let text = "---\nDescription: \"Fix it\"\n# a comment\n\nroles: 'coder, qa_tester'\n---\nBody here\n";
        let (fields, body) = parse(text).unwrap();
        assert_eq!(fields["description"], "Fix it");
        assert_eq!(fields["roles"], "coder, qa_tester");
        assert_eq!(body, "Body here");
    }

    #[test]
    fn a_byte_order_mark_and_windows_line_endings_are_fine() {
        let (fields, body) = parse("\u{feff}---\r\ndescription: x\r\n---\r\nBody\r\n").unwrap();
        assert_eq!(fields["description"], "x");
        assert_eq!(body, "Body");
    }

    #[test]
    fn a_dash_line_that_is_not_the_first_is_just_text() {
        let (fields, body) = parse("Intro\n---\nmore\n").unwrap();
        assert!(fields.is_empty());
        assert_eq!(body, "Intro\n---\nmore");
    }

    #[test]
    fn broken_frontmatter_is_an_error_with_the_line() {
        assert!(
            parse("---\nnot a field\n---\nx")
                .unwrap_err()
                .contains("line 2")
        );
        assert!(
            parse("---\nname: a\nother: b")
                .unwrap_err()
                .contains("not closed")
        );
    }

    #[test]
    fn empty_text_is_empty() {
        assert_eq!(parse("").unwrap(), (BTreeMap::new(), ""));
    }

    #[test]
    fn a_missing_directory_means_nothing_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = scan(&dir.path().join("nope"), "SKILL.md");
        assert!(loaded.items.is_empty() && loaded.problems.is_empty());
    }

    #[test]
    fn finds_both_layouts_in_name_order() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "zeta/SKILL.md", "Z body");
        write(dir.path(), "alpha.md", "A body");
        write(dir.path(), "notes.txt", "ignored");
        write(dir.path(), ".hidden.md", "ignored");

        let loaded = scan(dir.path(), "SKILL.md");

        let names: Vec<_> = loaded.items.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["alpha", "zeta"]);
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
        assert_eq!(loaded.items[1].body, "Z body");
    }

    #[test]
    fn one_bad_entry_is_reported_and_the_rest_still_load() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "good/SKILL.md", "ok");
        write(dir.path(), "Bad Name/SKILL.md", "x");
        write(dir.path(), "empty-dir/readme.txt", "x");
        write(dir.path(), "broken.md", "---\noops\n---\nx");

        let loaded = scan(dir.path(), "SKILL.md");

        assert_eq!(loaded.items.len(), 1);
        let problems = loaded.problems.join("\n");
        assert!(
            problems.contains("Bad Name: the name must be"),
            "{problems}"
        );
        assert!(
            problems.contains("empty-dir: no SKILL.md inside"),
            "{problems}"
        );
        assert!(
            problems.contains("broken: frontmatter line 2"),
            "{problems}"
        );
    }

    #[test]
    fn a_declared_name_must_match_where_it_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "real.md", "---\nname: other\n---\nx");

        let loaded = scan(dir.path(), "SKILL.md");

        assert!(loaded.items.is_empty());
        assert!(loaded.problems[0].contains("`name: other`"));
    }

    #[test]
    fn two_entries_with_one_name_keep_the_first() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "dup/SKILL.md", "from the directory");
        write(dir.path(), "dup.md", "from the file");

        let loaded = scan(dir.path(), "SKILL.md");

        assert_eq!(loaded.items.len(), 1);
        assert!(loaded.problems[0].contains("two with this name"));
    }

    #[test]
    fn oversized_and_non_utf8_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "big.md",
            &"x".repeat(MAX_FILE_BYTES as usize + 1),
        );
        fs::write(dir.path().join("binary.md"), [0xff, 0xfe, 0x00]).unwrap();

        let loaded = scan(dir.path(), "SKILL.md");

        assert!(loaded.items.is_empty());
        let problems = loaded.problems.join("\n");
        assert!(problems.contains("big: larger than 64 KiB"), "{problems}");
        assert!(problems.contains("binary: not valid UTF-8"), "{problems}");
    }

    #[test]
    fn a_file_at_the_size_limit_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "max.md", &"x".repeat(MAX_FILE_BYTES as usize));
        assert_eq!(scan(dir.path(), "SKILL.md").items.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("outside.txt");
        fs::write(&secret, "secret").unwrap();
        let skills = dir.path().join("skills");
        fs::create_dir(&skills).unwrap();
        symlink(&secret, skills.join("leak.md")).unwrap();
        symlink(dir.path(), skills.join("loop")).unwrap();
        write(&skills, "inner/x", "x");
        symlink(&secret, skills.join("inner/SKILL.md")).unwrap();

        let loaded = scan(&skills, "SKILL.md");

        assert!(loaded.items.is_empty());
        let problems = loaded.problems.join("\n");
        assert!(
            problems.contains("leak.md: symlinks are not followed"),
            "{problems}"
        );
        assert!(
            problems.contains("loop: symlinks are not followed"),
            "{problems}"
        );
        assert!(
            problems.contains("inner: symlinks are not followed"),
            "{problems}"
        );
    }

    #[test]
    fn too_many_entries_are_cut_with_a_note() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..MAX_ENTRIES + 5 {
            write(dir.path(), &format!("s{index:04}.md"), "x");
        }

        let loaded = scan(dir.path(), "SKILL.md");

        assert_eq!(loaded.items.len(), MAX_ENTRIES);
        assert!(loaded.problems[0].contains("rest were ignored"));
    }

    #[test]
    fn the_first_line_stands_in_for_a_missing_description() {
        assert_eq!(first_line("\n# Title here\nmore"), "Title here");
        assert_eq!(first_line(""), "");
        assert!(first_line(&"w".repeat(200)).chars().count() <= 80);
    }
}
