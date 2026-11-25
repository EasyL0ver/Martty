use super::*;

fn link(text: &str, needle: &str) -> Option<String> {
    let at = text.find(needle).expect("needle in text");
    link_at(text, text[..at].chars().count())
}

#[test]
fn urls_are_trimmed_of_punctuation() {
    assert_eq!(link("see https://example.com/a?b=1.", "example").as_deref(), Some("https://example.com/a?b=1"));
    assert_eq!(link("(https://x.dev/a_(b))", "x.dev").as_deref(), Some("https://x.dev/a_(b)"));
    assert_eq!(link("label (https://x.dev/p)", "x.dev").as_deref(), Some("https://x.dev/p"));
    assert_eq!(link("<https://x.dev/p>,", "x.dev").as_deref(), Some("https://x.dev/p"));
}

#[test]
fn absolute_paths_keep_their_position_suffix() {
    assert_eq!(
        link("edit C:\\repos\\setup\\a.cs:12, then", "setup").as_deref(),
        Some("C:\\repos\\setup\\a.cs:12")
    );
    assert_eq!(link("at `C:/x/y.rs:3:4`.", "y.rs").as_deref(), Some("C:/x/y.rs:3:4"));
    assert_eq!(link("(C:\\x\\a.cs(12,5))", "a.cs").as_deref(), Some("C:\\x\\a.cs(12,5)"));
    assert_eq!(link("share \\\\srv\\d\\f.txt", "srv").as_deref(), Some("\\\\srv\\d\\f.txt"));
    assert_eq!(link("path:C:\\x\\y", "C:").as_deref(), Some("C:\\x\\y"));
}

#[test]
fn click_outside_a_link_finds_nothing() {
    assert_eq!(link("plain words here", "words"), None);
    assert_eq!(link("a  b", " "), None);
}

#[test]
fn relative_words_need_a_separator_or_extension() {
    assert_eq!(link("see src/app.rs:10 now", "app").as_deref(), Some("src/app.rs:10"));
    assert_eq!(link("open README.md.", "README").as_deref(), Some("README.md"));
    assert_eq!(link("version 1.2 out", "1.2"), None);
}

#[test]
fn split_position_variants() {
    assert_eq!(split_position("C:\\a\\b.rs:12"), ("C:\\a\\b.rs", Some(12), None));
    assert_eq!(split_position("C:\\a\\b.rs:12:5"), ("C:\\a\\b.rs", Some(12), Some(5)));
    assert_eq!(split_position("b.rs:12-20"), ("b.rs", Some(12), None));
    assert_eq!(split_position("b.rs(7,2)"), ("b.rs", Some(7), Some(2)));
    assert_eq!(split_position("b.rs#L9-L12"), ("b.rs", Some(9), None));
    assert_eq!(split_position("C:\\a\\b"), ("C:\\a\\b", None, None));
    assert_eq!(split_position("C:"), ("C:", None, None));
}

#[test]
fn wrapped_rows_join_back() {
    let rows = [
        Row { text: "path C:\\repos\\setup\\copilot-h", start: 2, continues: true },
        Row { text: "ost\\src\\Daemon.cs:40 is it", start: 2, continues: false },
        Row { text: "next paragraph", start: 2, continues: false },
    ];
    let want = "C:\\repos\\setup\\copilot-host\\src\\Daemon.cs:40".to_string();
    // A click on either part finds the whole path.
    assert_eq!(link_in_rows(&rows, 0, 10).first(), Some(&want));
    assert_eq!(link_in_rows(&rows, 1, 3).first(), Some(&want));
    // The row alone is the second candidate.
    assert_eq!(link_in_rows(&rows, 1, 3).get(1).map(String::as_str), Some("ost\\src\\Daemon.cs:40"));
    // Clicks in the indent or on prose find nothing.
    assert!(link_in_rows(&rows, 0, 0).is_empty());
    assert!(link_in_rows(&rows, 2, 4).is_empty());
}

#[test]
fn resolve_urls_and_paths() {
    let cwd = Path::new("C:\\work");
    let none = |_: &Path| false;
    assert_eq!(resolve("https://x.dev", cwd, none), Some(Target::Url("https://x.dev".into())));
    assert_eq!(
        resolve("C:\\a\\b.rs:3:4", cwd, none),
        Some(Target::Path { path: "C:\\a\\b.rs".into(), line: Some(3), col: Some(4) })
    );
    assert_eq!(
        resolve("file:///C:/a%20b/c.txt", cwd, none),
        Some(Target::Path { path: "C:/a b/c.txt".into(), line: None, col: None })
    );
    // Relative paths must exist under the cwd.
    assert_eq!(resolve("src/app.rs:9", cwd, none), None);
    let only_app = |p: &Path| p == Path::new("C:\\work").join("src/app.rs");
    assert_eq!(
        resolve("./src/app.rs:9", cwd, only_app),
        Some(Target::Path { path: Path::new("C:\\work").join("src/app.rs"), line: Some(9), col: None })
    );
}

#[test]
fn pick_prefers_existing_paths() {
    let a = Target::Path { path: "C:\\joined-wrong".into(), line: None, col: None };
    let b = Target::Path { path: "C:\\real".into(), line: None, col: None };
    let real = |p: &Path| p == Path::new("C:\\real");
    assert_eq!(pick(vec![a, b], real), Some(Target::Path { path: "C:\\real".into(), line: None, col: None }));
    assert_eq!(pick(Vec::new(), real), None);
}
