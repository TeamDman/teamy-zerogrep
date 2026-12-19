use super::FileOutline;
use super::FunctionUnit;
use super::definitions;
#[cfg(feature = "treesitter")]
use super::outline_ts;
use crate::packer::CODE_EXTS;
use crate::packer::DOC_EXTS;
use crate::packer::Files;
use crate::packer::extension;
use crate::packer::normalize_text;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;
use teamy_cancellation::CancellationScope;

pub(super) const MAX_OUTLINE_CHARS: usize = 6_000;
pub(super) const MAX_SIG_CHARS: usize = 140;

pub(super) fn clip(text: String, limit: usize) -> String {
    if let Some((offset, _)) = text.char_indices().nth(limit) {
        let cut = text[..offset].rfind('\n').unwrap_or(offset);
        format!("{}\n…", &text[..cut])
    } else {
        text
    }
}

fn import_header(ext: &str, lines: &[&str]) -> Option<String> {
    let mut imports = BTreeSet::new();
    let mut go_group = false;
    for &line in lines {
        let line = line.trim();
        if ext == ".go" && line.starts_with("import (") {
            go_group = true;
            continue;
        }
        if go_group && line.starts_with(')') {
            go_group = false;
            continue;
        }
        let spec = if go_group {
            Some(line)
        } else if let Some((_, spec)) = line.split_once("require(") {
            Some(spec.split(')').next().unwrap_or_default())
        } else if let Some(rest) = line.strip_prefix("from ") {
            Some(rest)
        } else if let Some(rest) = line.strip_prefix("} from ") {
            Some(rest)
        } else if let Some(rest) = line.strip_prefix("export ").or_else(|| {
            line.strip_prefix("import ")
                .filter(|rest| rest.contains(" from "))
        }) {
            rest.split_once(" from ").map(|(_, spec)| spec)
        } else {
            [
                "import ",
                "use ",
                "pub use ",
                "#include ",
                "require_relative ",
                "require ",
            ]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
        };
        if let Some(spec) = spec {
            let spec = spec.trim_end_matches(';').trim_matches(['\'', '"']);
            if !spec.is_empty() && spec != "{" {
                imports.insert(spec.chars().take(MAX_SIG_CHARS).collect::<String>());
            }
        }
        if imports.len() >= 40 {
            break;
        }
    }
    format_imports(imports)
}

pub(super) fn format_imports(imports: BTreeSet<String>) -> Option<String> {
    if imports.is_empty() {
        return None;
    }
    let joined = imports.into_iter().collect::<Vec<_>>().join(", ");
    Some(clip(format!("imports: {joined}"), 800))
}

fn python_signature(signature: &str, class: bool) -> String {
    let signature = if class && !signature.contains('(') {
        let name = signature.split(':').next().unwrap_or_default();
        format!("{}()", name.trim_end())
    } else {
        let sig = signature.trim_end_matches(':');
        sig.rsplit_once("):")
            .map_or_else(|| sig.into(), |(head, _)| format!("{head})"))
    };
    signature.chars().take(MAX_SIG_CHARS).collect()
}

fn python_definitions(
    path: &str,
    lines: &[&str],
    signatures: &mut Vec<String>,
) -> Vec<FunctionUnit> {
    let mut units: Vec<FunctionUnit> = Vec::new();
    // An open class contributes a name, an open function also has a unit to close.
    let mut stack: Vec<(usize, &str, Option<usize>)> = Vec::new();
    let mut definitions = definitions(path, lines).into_iter().peekable();
    let mut previous = 0;
    let mut in_signature = false;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        // Closing parentheses in a multi-line declaration are often dedented
        // to the declaration's own column. They don't close the function.
        if in_signature && definitions.peek().is_none_or(|&(n, _, _)| n != i + 1) {
            in_signature = !trimmed.contains(')');
            previous = i + 1;
            continue;
        }
        let indent = line.len() - trimmed.len();
        while stack.last().is_some_and(|&(depth, _, _)| depth >= indent) {
            if let Some((_, _, Some(unit))) = stack.pop() {
                units[unit].end = previous;
            }
        }
        previous = i + 1;
        let Some((start, name, signature)) = definitions.next_if(|&(n, _, _)| n == previous) else {
            continue;
        };
        let is_class = signature.split_whitespace().next() == Some("class");
        in_signature = signature.contains('(') && !signature.contains(')');
        if !stack.iter().any(|(_, _, unit)| unit.is_some()) {
            let pad = "  ".repeat(stack.len());
            let sig = python_signature(signature, is_class);
            signatures.push(format!("{pad}{sig}"));
        }
        if is_class {
            stack.push((indent, name, None));
            continue;
        }
        let kind = match stack.last() {
            None => "function",
            Some((_, _, None)) => "method",
            Some((_, _, Some(_))) => "nested",
        };
        let mut first = start;
        while first > 1 && lines[first - 2].trim_start().starts_with('@') {
            first -= 1;
        }
        let mut names: Vec<_> = stack.iter().map(|&(_, name, _)| name).collect();
        names.push(name);
        stack.push((indent, name, Some(units.len())));
        units.push(FunctionUnit {
            file: path.into(),
            qualname: names.join("."),
            start,
            end: start,
            kind: kind.into(),
            first,
        });
    }
    for (_, _, index) in stack {
        if let Some(i) = index {
            units[i].end = previous;
        }
    }
    units
}

fn regex_outline(path: &str, ext: &str, lines: &[&str]) -> FileOutline {
    let mut signatures: Vec<_> = import_header(ext, lines).into_iter().collect();
    let python = matches!(ext, ".py" | ".pyi");
    let functions = if python {
        python_definitions(path, lines, &mut signatures)
    } else {
        let starts = definitions(path, lines);
        starts
            .iter()
            .enumerate()
            .map(|(i, &(start, name, line))| {
                signatures.push(line.chars().take(MAX_SIG_CHARS).collect());
                FunctionUnit {
                    file: path.into(),
                    qualname: name.into(),
                    start,
                    end: starts.get(i + 1).map_or(lines.len(), |next| next.0 - 1),
                    kind: "function".into(),
                    first: start,
                }
            })
            .collect()
    };
    FileOutline {
        path: path.into(),
        outline: clip(signatures.join("\n"), MAX_OUTLINE_CHARS),
        lines: lines.len(),
        functions,
        language: if python { "python" } else { "code" }.into(),
    }
}

/// Build one outline with the same line boundaries as a packed snapshot.
#[must_use]
pub fn outline_file(path: &str, text: &str) -> FileOutline {
    let ext = extension(path);
    let normalized = normalize_text(text);
    let lines: Vec<_> = normalized.split_terminator('\n').collect();
    if CODE_EXTS.contains(&ext.as_str()) {
        #[cfg(feature = "treesitter")]
        if let Some(outline) = outline_ts::extract(path, &ext, &normalized, &lines) {
            return outline;
        }
        return regex_outline(path, &ext, &lines);
    }
    let prose = DOC_EXTS.contains(&ext.as_str());
    let mut body = Vec::new();
    if prose {
        let heading = pattern!(r"^#{1,4}\s+\S");
        body.extend(
            lines
                .iter()
                .filter(|l| heading.is_match(l))
                .take(60)
                .map(|l| l.trim().chars().take(120).collect::<String>()),
        );
    }
    if body.is_empty() {
        body.extend(
            lines
                .iter()
                .filter(|l| !l.trim().is_empty())
                .take(if prose { 6 } else { 8 })
                .map(|l| if prose { l.trim() } else { l.trim_end() })
                .map(|l| l.chars().take(120).collect::<String>()),
        );
    }
    FileOutline {
        path: path.into(),
        outline: clip(body.join("\n"), if prose { 2_500 } else { 1_200 }),
        lines: lines.len(),
        functions: vec![],
        language: if prose { "prose" } else { "other" }.into(),
    }
}

/// # Errors
/// Cancellation before, during or after parallel extraction.
pub fn build_skeleton(
    files: &Files,
    c: &CancellationScope,
) -> eyre::Result<BTreeMap<String, FileOutline>> {
    c.bail_if_cancelled()?;
    let outlines = files
        .par_iter()
        .map(|(path, text)| {
            c.bail_if_cancelled()?;
            Ok((path.clone(), outline_file(path, text)))
        })
        .collect::<eyre::Result<_>>()?;
    c.bail_if_cancelled()?;
    Ok(outlines)
}

#[must_use]
pub fn enclosing_function(units: &[FunctionUnit], line: usize) -> Option<&FunctionUnit> {
    units
        .iter()
        .filter(|u| (u.start..=u.end).contains(&line))
        .max_by_key(|u| (u.start, Reverse(u.end)))
}

#[must_use]
pub fn numbered(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in normalize_text(text).split_terminator('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let _ = write!(out, "{}| {line}", i + 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use teamy_cancellation::CancellationToken;

    #[test]
    fn nested_python_units_and_line_numbers_match_disk() {
        let text = "import pkg\nclass Gateway:\n    @logged\n    async def charge(self):\n        def retry():\n            pass\n        return retry()\n\ndef total(): pass\n";
        let file = outline_file("pay.py", text);
        assert_eq!(
            file.outline,
            "imports: pkg\nclass Gateway()\n  async def charge(self)\ndef total()"
        );
        assert_eq!(file.lines, 9);
        assert_eq!(file.functions.len(), 3);
        let outer = &file.functions[0];
        assert_eq!(
            (outer.kind.as_str(), outer.first, outer.start, outer.end),
            ("method", 3, 4, 7)
        );
        let inner = enclosing_function(&file.functions, 6).unwrap();
        assert_eq!(inner.qualname, "Gateway.charge.retry");
        assert_eq!(inner.name(), "retry");
        assert_eq!(inner.kind, "nested");
        assert_eq!(enclosing_function(&file.functions, 7), Some(outer));
        assert!(enclosing_function(&file.functions, 8).is_none());
        assert_eq!(numbered("a\r\n\r\nb\rc\n"), "1| a\n2| \n3| b\n4| c");
        let multi = outline_file("a.py", "def query(\n    arg,\n):\n    return arg\n");
        assert_eq!(multi.functions[0].end, 4);
    }

    #[test]
    fn parallel_outline_extracts_code_and_docs() -> eyre::Result<()> {
        let files = Files::from([
            (
                "app.rs".into(),
                "use crate::server;\npub(crate) async fn load() {\n}\nfn close() {}".into(),
            ),
            (
                "api.ts".into(),
                "import { load } from './app';\nexport const run = () => load();".into(),
            ),
            (
                "api.go".into(),
                "import \"fmt\"\nfunc (c *Client) Send() {}".into(),
            ),
            (
                "api.py".into(),
                "from .app import load\ndef run(): pass".into(),
            ),
            ("guide.md".into(), "# Heading\nDetails\n## Help\n".into()),
            ("config.ini".into(), "\n  key=x\n".into()),
        ]);
        CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
            let outlines = build_skeleton(&files, &c)?;
            assert!(outlines.keys().eq(files.keys()));
            assert_eq!(outlines["app.rs"].functions[0].end, 3);
            assert_eq!(outlines["app.rs"].functions[1].qualname, "close");
            let go_name = if outlines["api.go"].has_exact_spans() {
                "Client.Send"
            } else {
                "Send"
            };
            for (p, name) in [
                ("api.go", go_name),
                ("api.ts", "run"),
                ("api.py", "run"),
                ("app.rs", "load"),
            ] {
                assert!(outlines[p].outline.starts_with("imports: "));
                assert_eq!(outlines[p].functions[0].qualname, name);
            }
            assert_eq!(outlines["guide.md"].outline, "# Heading\n## Help");
            assert_eq!(outlines["config.ini"].outline, "  key=x");
            Ok(())
        })
    }
}
