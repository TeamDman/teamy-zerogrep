//! Definition lines grouped by language family. A definition with an explicit
//! keyword can have a name which would be a control word in a bare signature.
use crate::packer::extension;
use regex::Regex;

pub const MAX_LINE: usize = 400;
const NOT_NAMES: &str = "if else for while switch catch return do try finally new throw typeof
await yield case default sizeof defined elif with function foreach when match loop until unless
using lock fixed assert delete super this constructor";

fn family(ext: &str) -> Vec<(&'static Regex, bool)> {
    match ext {
        ".py" | ".pyi" => vec![(
            pattern!(r"^\s*(?:async\s+)?(?:def|class)\s+([A-Za-z_]\w*)"),
            false,
        )],
        ".go" => vec![
            (pattern!(r"^func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)"), false),
            (pattern!(r"^type\s+([A-Za-z_]\w*)\b"), false),
        ],
        ".rs" => vec![
            (
                pattern!(
                    r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:default\s+|const\s+|async\s+|unsafe\s+|extern\s+"[^"]*"\s+)*fn\s+([A-Za-z_]\w*)"#
                ),
                false,
            ),
            (
                pattern!(
                    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:struct|enum|trait|mod|type|union)\s+([A-Za-z_]\w*)"
                ),
                false,
            ),
            (
                pattern!(
                    r"^\s*(?:unsafe\s+)?impl(?:<[^{]*?>)?\s+(?:[\w:<>,\s'&]+?\s+for\s+)?([A-Za-z_][\w:]*)"
                ),
                false,
            ),
            (pattern!(r"^\s*macro_rules!\s+([A-Za-z_]\w*)"), false),
        ],
        ".js" | ".jsx" | ".mjs" | ".cjs" | ".ts" | ".tsx" | ".mts" | ".cts" | ".vue"
        | ".svelte" => js_patterns(),
        ".java" | ".kt" | ".cs" | ".scala" | ".swift" | ".php" => jvm_patterns(),
        ".c" | ".h" | ".cc" | ".cpp" | ".cxx" | ".hh" | ".hpp" | ".hxx" | ".m" => vec![
            (
                pattern!(
                    r"^(?:[A-Za-z_][\w\s*&:<>,~\[\]]*?[\s*&])?([A-Za-z_~][\w:~]*)\s*\([^;{}]*\)?\s*(?:const\s*)?(?:noexcept\s*)?(?:override\s*)?(?:\{(?:.*\})?)?\s*$"
                ),
                true,
            ),
            (
                pattern!(r"^(?:typedef\s+)?(?:struct|class|enum|union|namespace)\s+([A-Za-z_]\w*)"),
                false,
            ),
            (pattern!(r"^#\s*define\s+([A-Za-z_]\w*)\("), false),
        ],
        _ => vec![],
    }
}

fn js_patterns() -> Vec<(&'static Regex, bool)> {
    vec![
        (
            pattern!(
                r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)"
            ),
            false,
        ),
        (
            pattern!(
                r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?(?:class|interface|enum|namespace)\s+([A-Za-z_$][\w$]*)"
            ),
            false,
        ),
        (
            pattern!(
                r"^\s*(?:export\s+)?(?:declare\s+)?type\s+([A-Za-z_$][\w$]*)\s*(?:<[^=]*>)?\s*="
            ),
            false,
        ),
        (
            pattern!(
                r"^(?:export\s+)?(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|\(|[A-Za-z_$][\w$]*\s*=>|<)"
            ),
            false,
        ),
        (
            pattern!(
                r"^\s{1,8}(?:(?:public|private|protected|static|async|readonly|override|get|set)\s+)*\*?([A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\([^)]*\)\s*(?::\s*[^{;]+)?\{"
            ),
            true,
        ),
        (
            pattern!(r"^(?:module\.)?exports\.([A-Za-z_$][\w$]*)\s*="),
            false,
        ),
    ]
}

fn jvm_patterns() -> Vec<(&'static Regex, bool)> {
    vec![
        (
            pattern!(
                r"^\s*(?:(?:public|private|protected|internal|static|final|abstract|sealed|open|data|partial)\s+)*(?:class|interface|enum|record|object|struct|trait|protocol|extension)\s+([A-Za-z_]\w*)"
            ),
            false,
        ),
        (
            pattern!(
                r"^\s*(?:(?:public|private|protected|internal|static|override|open|suspend|inline)\s+)*(?:fun|func|def|function)\s+(?:<[^>]+>\s+)?(?:[\w.]+\.)?([A-Za-z_]\w*)"
            ),
            false,
        ),
        (
            pattern!(
                r"^\s*(?:(?:public|private|protected|internal|static|final|abstract|synchronized|override|native|default|virtual|async|suspend|inline|open)\s+)+(?:<[^>]+>\s+)?(?:[\w.?]+(?:<[^()]*>)?(?:\[\])*\s+)?([A-Za-z_]\w*)\s*\([^;{]*(?:\{|$)"
            ),
            true,
        ),
        (
            pattern!(r"^\s+[\w.?]+(?:<[^()]*>)?(?:\[\])*\s+([A-Za-z_]\w*)\s*\([^;{}]*\)[^;{}]*\{"),
            true,
        ),
    ]
}

/// One-based line, name and trimmed signature in file order.
#[must_use]
pub fn definitions<'a>(path: &str, lines: &[&'a str]) -> Vec<(usize, &'a str, &'a str)> {
    let mut patterns = family(&extension(path));
    patterns.push((pattern!(r"^\s*(?:export\s+|public\s+|private\s+|protected\s+|static\s+|async\s+|pub(?:\([a-z]+\))?\s+|final\s+|abstract\s+)*(?:def|class|function|func|fn|struct|enum|interface|type|impl|trait|module|object|protocol|extension)\s+([A-Za-z_$][\w$]*)"), false));
    let mut found = Vec::new();
    for (index, &line) in lines.iter().enumerate() {
        if line.chars().take(MAX_LINE).count() == MAX_LINE || line.trim().is_empty() {
            continue;
        }
        for &(pattern, bare) in &patterns {
            if let Some(name) = pattern.captures(line).and_then(|c| c.get(1)) {
                if bare
                    && (NOT_NAMES.split_whitespace().any(|n| n == name.as_str())
                        || matches!(
                            line.split_whitespace().next(),
                            Some(
                                "return"
                                    | "new"
                                    | "throw"
                                    | "else"
                                    | "case"
                                    | "await"
                                    | "yield"
                                    | "do"
                                    | "try"
                            )
                        ))
                {
                    continue;
                }
                found.push((index + 1, name.as_str(), line.trim()));
                break;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names<'a>(path: &str, text: &'a str) -> Vec<&'a str> {
        definitions(path, &text.lines().collect::<Vec<_>>())
            .into_iter()
            .map(|(_, n, _)| n)
            .collect()
    }

    #[test]
    fn recognizes_language_signatures_and_filters_control_flow() {
        assert_eq!(
            names(
                "a.go",
                "func (c *Cache) delete(k string) error {\nfunc New() *Cache {\n\tif x {"
            ),
            ["delete", "New"]
        );
        assert_eq!(
            names(
                "a.tsx",
                "export const useThing = <T,>(a: T) => {\n  private async load(id: string): Promise<void> {\n    if (x) {\nconst n = 5"
            ),
            ["useThing", "load"]
        );
        assert_eq!(
            names(
                "A.java",
                "public final class A {\n  public static <T> List<T> of(T a) {\n  void testAddsOne() {\n  else if (bad) {\n  return f(a);"
            ),
            ["A", "of", "testAddsOne"]
        );
        assert_eq!(
            names(
                "a.cs",
                "    public async Task<Dictionary<string, int>> GetAsync(int id)"
            ),
            ["GetAsync"]
        );
        assert_eq!(
            names("a.kt", "private suspend fun loadUser(id: Int) {"),
            ["loadUser"]
        );
        assert_eq!(names("a.swift", "public func greet() {"), ["greet"]);
        assert_eq!(
            names(
                "Repo.java",
                "  public int size() { return 1; }\n  int count() { return 2; }"
            ),
            ["size", "count"]
        );
        assert_eq!(
            names("a.php", "public static function save($id) {"),
            ["save"]
        );
        assert_eq!(
            names(
                "a.cpp",
                "static int\nfoo_bar(int x)\n{\nint proto(int a);\nif (x) {\n#define MAX(a, b) 1\nvoid Foo::bar() const {}"
            ),
            ["foo_bar", "MAX", "Foo::bar"]
        );
        assert_eq!(
            names("a.py", "def match(a):\nclass default:"),
            ["match", "default"]
        );
        assert_eq!(
            names("a.js", &format!("function f() {}", "x".repeat(MAX_LINE))),
            Vec::<&str>::new()
        );
    }
}
