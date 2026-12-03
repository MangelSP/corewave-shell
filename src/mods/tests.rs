use std::fs;

use super::*;

fn install(dir: &Path, relative: &str, text: &str) {
    let path = dir.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A config whose mods live in `dir`, with `on` switched on.
fn config(dir: &Path, on: &[&str]) -> Config {
    let mut config = Config::default();
    config.mods.dir = Some(dir.to_path_buf());
    for name in on {
        config.mods.enabled.insert((*name).to_owned(), true);
    }
    config
}

#[test]
fn loads_a_mod_with_its_roles_and_description() {
    let dir = tempfile::tempdir().unwrap();
    install(
        dir.path(),
        "tests-first/MOD.md",
        "---\ndescription: Write tests first\nroles: coder, qa_tester\n---\nAlways write a failing test first.",
    );

    let loaded = load(dir.path());

    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let item = &loaded.items[0];
    assert_eq!(item.name, "tests-first");
    assert_eq!(item.description, "Write tests first");
    assert_eq!(item.roles, [Role::Coder, Role::QaTester]);
    assert_eq!(item.instructions, "Always write a failing test first.");
}

#[test]
fn a_mod_without_roles_applies_to_every_role() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "polite.md", "Be polite.");
    let item = &load(dir.path()).items[0];

    assert!(item.roles.is_empty());
    for role in Role::ALL {
        assert!(item.applies_to(role));
    }
}

#[test]
fn a_mod_with_roles_applies_only_to_those() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "m.md", "---\nroles: coder\n---\nx");
    let item = &load(dir.path()).items[0];

    assert!(item.applies_to(Role::Coder));
    assert!(!item.applies_to(Role::Architect));
}

#[test]
fn roles_can_be_separated_by_commas_or_spaces_and_repeats_are_dropped() {
    assert_eq!(
        parse_roles("coder qa_tester,coder").unwrap(),
        [Role::Coder, Role::QaTester]
    );
}

#[test]
fn an_unknown_role_skips_the_mod_and_names_the_role() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "m.md", "---\nroles: coder, boss\n---\nx");

    let loaded = load(dir.path());

    assert!(loaded.items.is_empty());
    assert!(
        loaded.problems[0].contains("unknown role `boss`"),
        "{:?}",
        loaded.problems
    );
}

#[test]
fn a_mod_without_text_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "m.md", "---\ndescription: x\n---\n");
    assert_eq!(load(dir.path()).problems, ["m: the mod has no text"]);
}

#[test]
fn every_mod_is_off_until_switched_on() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "a.md", "A");
    install(dir.path(), "b.md", "B");

    let none = active(&config(dir.path(), &[]));
    assert!(none.mods.is_empty() && none.warnings.is_empty());

    let some = active(&config(dir.path(), &["b"]));
    assert_eq!(some.mods.len(), 1);
    assert_eq!(some.mods[0].name, "b");
}

#[test]
fn a_mod_set_to_false_is_off() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "a.md", "A");
    let mut config = config(dir.path(), &[]);
    config.mods.enabled.insert("a".into(), false);

    assert!(active(&config).mods.is_empty());
    assert!(!is_enabled(&config, "a"));
}

#[test]
fn an_enabled_mod_that_is_missing_or_broken_is_warned_about_not_dropped_silently() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "broken.md", "---\nroles: boss\n---\nx");

    let result = active(&config(dir.path(), &["broken", "gone"]));

    assert!(result.mods.is_empty());
    assert_eq!(result.warnings.len(), 2);
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("`broken`") && w.contains("unknown role"))
    );
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("`gone`") && w.contains("not installed"))
    );
}

#[test]
fn find_names_what_is_installed_when_the_name_is_wrong() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path(), "a.md", "x");
    let loaded = load(dir.path());

    assert!(find(&loaded, "a").is_ok());
    assert!(find(&loaded, "z").unwrap_err().contains("installed: a"));
    assert!(
        find(&Loaded::default(), "z")
            .unwrap_err()
            .contains("none are installed")
    );
}

#[test]
fn the_listing_shows_state_roles_and_leftovers() {
    let dir = tempfile::tempdir().unwrap();
    install(
        dir.path(),
        "on-one.md",
        "---\nroles: coder\ndescription: Scoped\n---\nx",
    );
    install(dir.path(), "off-one.md", "Plain");
    install(dir.path(), "Bad.md", "x");
    let config = config(dir.path(), &["on-one", "ghost"]);

    let text = describe(Some(dir.path()), &load(dir.path()), &config);

    let on = text.lines().find(|l| l.starts_with("on-one")).unwrap();
    assert!(
        on.contains("on") && on.contains("coder") && on.contains("Scoped"),
        "{on}"
    );
    let off = text.lines().find(|l| l.starts_with("off-one")).unwrap();
    assert!(off.contains("off") && off.contains("all"), "{off}");
    assert!(text.contains("`ghost` is on in the config but is not installed"));
    assert!(text.contains("Skipped:") && text.contains("Bad"));
    assert!(text.contains("/mods toggle <name>"));
}

#[test]
fn the_listing_for_an_empty_install_says_so() {
    let text = describe(None, &Loaded::default(), &Config::default());
    assert!(text.starts_with("No mods installed."));
}
