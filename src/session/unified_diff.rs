use similar::TextDiff;

#[must_use]
pub fn unified_file_diff(path: &str, base: Option<&str>, current: Option<&str>) -> String {
    let a = if base.is_some() || current.is_none() {
        format!("a/{path}")
    } else {
        "/dev/null".into()
    };
    let b = if current.is_some() {
        format!("b/{path}")
    } else {
        "/dev/null".into()
    };
    let mut out = format!("--- {a}\n+++ {b}\n");
    if base.is_some() && base == current {
        out.push_str("@@ reverted: file is identical to the base snapshot @@");
        return out;
    }
    let old = base.map_or_else(String::new, |s| format!("{s}\n"));
    let new = current.map_or_else(String::new, |s| format!("{s}\n"));
    let diff = TextDiff::from_lines(&old, &new);
    out.push_str(
        diff.unified_diff()
            .context_radius(3)
            .to_string()
            .trim_end_matches('\n'),
    );
    out
}

#[test]
fn unified_context_is_three_lines_on_both_sides() {
    let before = "a\nb\nc\nd\ne\nf\ng\nh\ni";
    let after = before.replace('e', "edited");
    let diff = unified_file_diff("example", Some(before), Some(&after));
    assert_eq!(
        diff,
        "--- a/example\n+++ b/example\n@@ -2,7 +2,7 @@\n b\n c\n d\n-e\n+edited\n f\n g\n h"
    );
}
