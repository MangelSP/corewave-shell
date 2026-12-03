use std::fs;

use super::*;

fn install(dir: &Path, relative: &str, text: &str) {
    let path = dir.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn skill(body: &str) -> Skill {
    Skill {
        name: "review".into(),
        description: "d".into(),
        body: body.into(),
    }
}

#[test]
fn loads_skills_with_their_descriptions() {
    let dir = tempfile::tempdir().unwrap();
    install(
        dir.path(),
        "review/SKILL.md",
        "---\ndescription: Review the diff\n---\nLook at the diff and list bugs.",
    );
    install(
        dir.path(),
        "refactor.md",
        "# Tidy the module\nMove things around.",
    );

    let loaded = load(dir.path());

    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert_eq!(loaded.items[0].name, "refactor");
    assert_eq!(loaded.items[0].description, "Tidy the module");
    assert_eq!(loaded.items[1].name, "review");
    assert_eq!(loaded.items[1].description, "Review the diff");
}

#[test]
fn a_skill_without_text_is_skipped_with_a_reason() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "empty.md", "---\ndescription: nothing\n---\n");

    let loaded = load(dir.path());

    assert!(loaded.items.is_empty());
    assert_eq!(loaded.problems, ["empty: the skill has no text"]);
}

#[test]
fn arguments_are_appended_when_there_is_no_marker() {
    let prompt = skill("Review the change.").prompt("  src/lib.rs  ");
    assert_eq!(
        prompt,
        "Run the user's skill `review`:\n\nReview the change.\n\nArguments: src/lib.rs"
    );
}

#[test]
fn the_marker_is_replaced_by_the_arguments() {
    let prompt = skill("Fix the bug in {{args}}, then test {{args}}.").prompt("parser.rs");
    assert!(prompt.ends_with("Fix the bug in parser.rs, then test parser.rs."));
    assert!(!prompt.contains("Arguments:"));
}

#[test]
fn no_arguments_means_the_text_as_it_is() {
    assert!(skill("Do it.").prompt("").ends_with("\n\nDo it."));
    assert!(skill("Do {{args}}.").prompt("").ends_with("Do ."));
}

#[test]
fn arguments_that_look_like_the_marker_are_not_expanded_again() {
    let prompt = skill("Look at {{args}}").prompt("{{args}} {{args}}");
    assert!(prompt.ends_with("Look at {{args}} {{args}}"));
}

#[test]
fn find_names_what_is_installed_when_the_name_is_wrong() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "a.md", "x");
    install(dir.path(), "b.md", "x");
    let loaded = load(dir.path());

    assert_eq!(find(&loaded, "a").unwrap().name, "a");
    let error = find(&loaded, "c").unwrap_err();
    assert!(
        error.contains("`c`") && error.contains("installed: a, b"),
        "{error}"
    );
}

#[test]
fn find_with_nothing_installed_says_so() {
    let error = find(&Loaded::default(), "a").unwrap_err();
    assert!(error.contains("none are installed"));
}

#[test]
fn the_listing_shows_skills_problems_and_where_to_put_more() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "good.md", "---\ndescription: Works\n---\nx");
    install(dir.path(), "Bad.md", "x");
    let loaded = load(dir.path());

    let text = describe(Some(dir.path()), &loaded);

    assert!(text.contains("good") && text.contains("Works"));
    assert!(text.contains("Skipped:") && text.contains("Bad"));
    assert!(text.contains(&dir.path().display().to_string()));
    assert!(text.contains("/skills run <name>"));
}

#[test]
fn the_listing_for_an_empty_install_says_so() {
    let text = describe(None, &Loaded::default());
    assert!(text.starts_with("No skills installed."));
    assert!(text.contains("skills.dir"));
}

#[test]
fn the_directory_comes_from_the_config_or_the_config_dir() {
    let mut config = Config::default();
    config.skills.dir = Some(PathBuf::from("/custom/skills"));
    assert_eq!(dir(&config), Some(PathBuf::from("/custom/skills")));
}
