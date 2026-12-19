//! Exact outlines for the bundled grammars. A recovered tree can contain
//! plausible but incomplete definitions, so reject the whole tree on errors.
use super::FileOutline;
use super::FunctionUnit;
use super::skeleton::MAX_OUTLINE_CHARS;
use super::skeleton::MAX_SIG_CHARS;
use super::skeleton::clip;
use super::skeleton::format_imports;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::btree_map::Entry;
use std::env;
use tree_sitter::Node;
use tree_sitter::Parser;
use tree_sitter::Tree;

thread_local! {
    static PARSERS: RefCell<BTreeMap<&'static str, Parser>> = const { RefCell::new(BTreeMap::new()) };
}

fn parse(ext: &str, text: &str) -> Option<(&'static str, Tree)> {
    let (language, grammar) = match ext {
        ".rs" => ("rust", tree_sitter_rust::LANGUAGE),
        ".py" | ".pyi" => ("python", tree_sitter_python::LANGUAGE),
        ".ts" | ".mts" | ".cts" => ("typescript", tree_sitter_typescript::LANGUAGE_TYPESCRIPT),
        ".tsx" => ("tsx", tree_sitter_typescript::LANGUAGE_TSX),
        ".js" | ".jsx" | ".mjs" | ".cjs" => ("javascript", tree_sitter_javascript::LANGUAGE),
        ".go" => ("go", tree_sitter_go::LANGUAGE),
        _ => return None,
    };
    PARSERS
        .try_with(|cache| {
            let mut cache = cache.try_borrow_mut().ok()?;
            let parser = match cache.entry(language) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let mut parser = Parser::new();
                    parser.set_language(&grammar.into()).ok()?;
                    entry.insert(parser)
                }
            };
            Some((language, parser.parse(text, None)?))
        })
        .ok()?
}

pub(super) fn extract(path: &str, ext: &str, text: &str, lines: &[&str]) -> Option<FileOutline> {
    if env::var_os("ZEROGREP_DISABLE_TREESITTER").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let (language, tree) = parse(ext, text)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut outline = OutlineTs {
        text,
        lines,
        scopes: Vec::new(),
        imports: BTreeSet::new(),
        signatures: Vec::new(),
        file: FileOutline {
            path: path.into(),
            language: language.into(),
            lines: lines.len(),
            outline: String::new(),
            functions: Vec::new(),
        },
    };
    outline.walk(root)?;
    if let Some(header) = format_imports(outline.imports) {
        outline.signatures.insert(0, header);
    }
    outline.file.outline = clip(outline.signatures.join("\n"), MAX_OUTLINE_CHARS);
    Some(outline.file)
}

/// Each pending node remembers how many enclosing names to keep. Siblings
/// share the same prefix even for deeply nested expression or JSX trees.
struct OutlineTs<'a> {
    text: &'a str,
    lines: &'a [&'a str],
    scopes: Vec<(&'a str, &'static str)>,
    imports: BTreeSet<String>,
    signatures: Vec<String>,
    file: FileOutline,
}

impl<'a> OutlineTs<'a> {
    fn walk(&mut self, root: Node<'_>) -> Option<()> {
        let mut stack = vec![(root, 0)];
        let mut cursor = root.walk();
        while let Some((node, depth)) = stack.pop() {
            self.scopes.truncate(depth);
            if self.imports.len() < 40
                && let Some(spec) = self.import(node)
            {
                let spec = spec.trim_matches(['"', '\'', '`']);
                self.imports.insert(compact(spec));
            }
            if let Some((name, kind)) = self.definition(node) {
                self.record(node, name, kind)?;
                self.scopes.push((name, kind));
            }
            let base = stack.len();
            stack.extend(
                node.named_children(&mut cursor)
                    .map(|child| (child, self.scopes.len())),
            );
            stack[base..].reverse();
        }
        Some(())
    }

    fn source(&self, node: Node<'_>) -> Option<&'a str> {
        self.text.get(node.byte_range())
    }

    fn import(&self, node: Node<'_>) -> Option<&'a str> {
        match node.kind() {
            "use_declaration" => self.source(node.child_by_field_name("argument")?),
            "import_spec" => self.source(node.child_by_field_name("path")?),
            "import_statement" if self.file.language == "python" => self
                .source(node)?
                .strip_prefix("import")
                .map(str::trim_start),
            "import_from_statement" | "future_import_statement" => {
                self.source(node)?.strip_prefix("from").map(str::trim_start)
            }
            "import_statement" | "export_statement" | "import_require_clause" => {
                self.source(node.child_by_field_name("source")?)
            }
            "call_expression"
                if self.source(node.child_by_field_name("function")?)? == "require" =>
            {
                let arg = node.child_by_field_name("arguments")?.named_child(0)?;
                (arg.kind() == "string").then(|| self.source(arg))?
            }
            _ => None,
        }
    }

    fn definition(&self, node: Node<'_>) -> Option<(&'a str, &'static str)> {
        let kind = match node.kind() {
            "impl_item" => {
                return Some((self.type_name(node.child_by_field_name("type")?)?, "impl"));
            }
            "mod_item" | "internal_module" => "module",
            "class_definition" => "class", // Python classes are outline headings.
            "class_declaration"
            | "abstract_class_declaration"
            | "class"
            | "interface_declaration"
            | "enum_declaration"
            | "type_alias_declaration"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "type_item"
            | "union_item"
            | "type_spec"
            | "type_alias" => "type",
            "function_item"
            | "function_signature_item"
            | "function_definition"
            | "function_declaration"
            | "generator_function_declaration"
            | "function_signature"
            | "method_declaration"
            | "method_definition"
            | "method_signature"
            | "abstract_method_signature" => "function",
            "variable_declarator"
                if matches!(
                    node.child_by_field_name("value")?.kind(),
                    "arrow_function" | "function_expression" | "generator_function"
                ) =>
            {
                "function"
            }
            _ => return None,
        };
        let name = self.source(node.child_by_field_name("name")?)?;
        Some((name, kind))
    }

    // Peel generic arguments, paths and pointer/reference receivers.
    fn type_name(&self, mut node: Node<'_>) -> Option<&'a str> {
        loop {
            node = match node.kind() {
                "type_identifier" | "identifier" => return self.source(node),
                "scoped_type_identifier" | "qualified_type" => node.child_by_field_name("name")?,
                "pointer_type" => node
                    .child_by_field_name("type")
                    .or_else(|| node.named_child(0))?,
                _ => node.child_by_field_name("type")?,
            };
        }
    }

    fn record(&mut self, node: Node<'_>, name: &str, kind: &str) -> Option<()> {
        let nested = self.scopes.iter().any(|&(_, k)| k == "function");
        let (first, start) = declaration_lines(node, self.text)?;
        let python = self.file.language == "python";
        if !nested {
            let sig = if python {
                self.python_signature(node, name)?
            } else {
                self.lines
                    .get(start - 1)?
                    .trim()
                    .chars()
                    .take(MAX_SIG_CHARS)
                    .collect()
            };
            self.signatures
                .push(format!("{}{sig}", "  ".repeat(self.scopes.len())));
        }
        if matches!(kind, "impl" | "module" | "class") {
            return Some(());
        }
        let mut names: Vec<_> = self.scopes.iter().map(|&(name, _)| name).collect();
        if let Some(receiver) = node.child_by_field_name("receiver") {
            names.push(self.type_name(receiver.named_child(0)?)?);
        }
        let kind = if kind == "type" {
            "type"
        } else if nested {
            "nested"
        } else if node.kind().starts_with("method")
            || self
                .scopes
                .last()
                .is_some_and(|&(_, k)| matches!(k, "class" | "impl" | "type"))
        {
            "method"
        } else {
            "function"
        };
        names.push(name);
        let end = last_line(node, python)?;
        if end < start || end > self.lines.len() {
            return None;
        }
        self.file.functions.push(FunctionUnit {
            file: self.file.path.clone(),
            qualname: names.join("."),
            kind: kind.into(),
            first,
            start,
            end,
        });
        Some(())
    }

    fn python_signature(&self, node: Node<'_>, name: &str) -> Option<String> {
        let params = node
            .child_by_field_name("parameters")
            .or_else(|| node.child_by_field_name("superclasses"));
        if let Some(params) = params {
            return Some(compact(
                self.text.get(node.start_byte()..params.end_byte())?,
            ));
        }
        Some(compact(&format!("class {name}()")))
    }
}

fn compact(text: &str) -> String {
    text.split_whitespace()
        .enumerate()
        .flat_map(|(i, word)| (i > 0).then_some(' ').into_iter().chain(word.chars()))
        .take(MAX_SIG_CHARS)
        .collect()
}

fn declaration_lines(node: Node<'_>, text: &str) -> Option<(usize, usize)> {
    // JS decorators can be children of the definition, while Rust attributes
    // and Python decorators are siblings of it.
    let mut head = node;
    if node
        .child(0)
        .is_some_and(|child| child.kind() == "decorator")
    {
        head = node
            .children(&mut node.walk())
            .find(|child| !matches!(child.kind(), "decorator" | "comment"))?;
    }
    let start = head.start_position().row + 1;
    let mut first = start;
    if node.kind() == "variable_declarator"
        && let Some(parent) = node.parent()
        && parent.named_child(0) == Some(node)
    {
        head = parent;
        first = head.start_position().row + 1;
    }
    while let Some(prev) = head.prev_sibling() {
        if prev.end_position().row + 2 < first {
            break;
        }
        // With a newline after export, TypeScript can parse the keyword
        // as a standalone identifier instead of an export_statement.
        let prefix = match prev.kind() {
            "attribute_item" | "decorator" | "export" | "default" => true,
            "expression_statement" => text.get(prev.byte_range()) == Some("export"),
            _ => false,
        };
        if !prefix {
            break;
        }
        first = prev.start_position().row + 1;
        head = prev;
    }
    Some((first, start))
}

fn last_line(mut node: Node<'_>, python: bool) -> Option<usize> {
    if python {
        // An indented comment after the last statement belongs to the block
        // in the concrete tree. Follow the final statement down past extras.
        node = node.child_by_field_name("body")?;
        if node.child_count() == 0 {
            return None;
        }
        while let Some(last) = (0..node.child_count())
            .rev()
            .filter_map(|i| node.child(i))
            .find(|child| !child.is_extra())
        {
            node = last;
        }
    }
    let end = node.end_position();
    Some(end.row + usize::from(end.column != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::expand_graph_neighbors;
    use crate::index::outline_file;
    use crate::packer::Files;
    use std::process::Command;
    use std::thread;

    fn spans(file: &FileOutline) -> Vec<(&str, &str, usize, usize, usize)> {
        file.functions
            .iter()
            .map(|u| {
                (
                    u.qualname.as_str(),
                    u.kind.as_str(),
                    u.first,
                    u.start,
                    u.end,
                )
            })
            .collect()
    }

    #[test]
    fn rust_attributes_types_methods_and_inner_functions() {
        let file = outline_file(
            "lib.rs",
            "use crate::service;\n\
            struct Foo<T>(T);\n\
            enum Status { Ready }\n\
            trait Worker {\n    fn run(&self);\n}\n\
            impl<T> Worker for Foo<T> {\n    #[inline]\n    pub fn bar() {\n        fn café() {}\n    }\n}\n\
            // between\n\nfn next() {}\n// after\n",
        );
        assert!(file.outline.starts_with("imports: crate::service\n"));
        assert_eq!(
            spans(&file),
            [
                ("Foo", "type", 2, 2, 2),
                ("Status", "type", 3, 3, 3),
                ("Worker", "type", 4, 4, 6),
                ("Worker.run", "method", 5, 5, 5),
                ("Foo.bar", "method", 8, 9, 11),
                ("Foo.bar.café", "nested", 10, 10, 10),
                ("next", "function", 15, 15, 15),
            ]
        );
        let file = outline_file(
            "lib.rs",
            "#[cold]\n\n#[inline]\nfn done() {}\n\n// gap\nfn more() {}\n",
        );
        assert_eq!(
            spans(&file),
            [("done", "function", 3, 4, 4), ("more", "function", 7, 7, 7),]
        );
    }

    #[test]
    fn python_keeps_adjacent_decorators_and_stops_at_the_last_statement() {
        let source = "from . import client\nclass Café:\n    @wrap(\n        client\n    )\n    @logged\n    def run(self):\n        def retry():\n            return '☕'\n        return retry()\n        # trailing\n\n# between\ndef next(): ...\n";
        for path in ["service.py", "service.pyi"] {
            let file = outline_file(path, source);
            assert!(
                file.outline
                    .starts_with("imports: . import client\nclass Café()")
            );
            assert_eq!(
                spans(&file),
                [
                    ("Café.run", "method", 3, 7, 10),
                    ("Café.run.retry", "nested", 8, 8, 9),
                    ("next", "function", 14, 14, 14),
                ]
            );
        }
    }

    #[test]
    fn typescript_exports_arrows_and_decorated_methods() {
        let source = "import { start } from './service';\nexport class Jobs {\n  @logged\n  run(): void {\n    start();\n  }\n}\nexport\nconst run = () => {\n  const inner = function () {};\n};\n\n// between\nexport const stop = () => 0;\n";
        for path in ["jobs.ts", "jobs.mts", "jobs.cts", "jobs.tsx"] {
            let file = outline_file(path, source);
            assert!(file.outline.starts_with("imports: ./service\n"));
            assert_eq!(
                spans(&file),
                [
                    ("Jobs", "type", 2, 2, 7),
                    ("Jobs.run", "method", 3, 4, 6),
                    ("run", "function", 8, 9, 11),
                    ("run.inner", "nested", 10, 10, 10),
                    ("stop", "function", 14, 14, 14),
                ],
                "{path}"
            );
        }
    }

    #[test]
    fn javascript_class_and_function_expression() {
        let source = "const api = require('./client');\nclass Job {\n  run() { return api(); }\n}\nconst run = function named() {\n  return 42;\n};\n// gap\n\nfunction next() {}\n";
        for path in ["jobs.js", "jobs.jsx", "jobs.mjs", "jobs.cjs"] {
            let file = outline_file(path, source);
            assert!(file.outline.starts_with("imports: ./client\n"));
            assert_eq!(
                spans(&file),
                [
                    ("Job", "type", 2, 2, 4),
                    ("Job.run", "method", 3, 3, 3),
                    ("run", "function", 5, 5, 7),
                    ("next", "function", 10, 10, 10),
                ],
                "{path}"
            );
        }
    }

    #[test]
    fn deep_jsx_does_not_recurse_or_lose_the_next_sibling() {
        let source = format!(
            "export const View = () => (\n{}💡{}\n);\n// gap\nconst next = () => null;",
            "<main>".repeat(1500),
            "</main>".repeat(1500)
        );
        for path in ["view.tsx", "view.jsx"] {
            let file = outline_file(path, &source);
            assert_eq!(
                spans(&file),
                [("View", "function", 1, 1, 3), ("next", "function", 5, 5, 5),]
            );
        }
    }

    #[test]
    fn go_import_group_and_receiver() {
        let source = "package main\nimport (\n  \"fmt\"\n  api \"example.org/service\"\n)\ntype Config struct {\n  Port int\n}\nfunc (s *Server) Serve() {\n  fmt.Println(s)\n}\n\n// gap\nfunc Done() {}\n";
        let file = outline_file("main.go", source);
        assert!(
            file.outline
                .starts_with("imports: example.org/service, fmt\n")
        );
        assert_eq!(
            spans(&file),
            [
                ("Config", "type", 6, 6, 8),
                ("Server.Serve", "method", 9, 9, 11),
                ("Done", "function", 14, 14, 14),
            ]
        );
    }

    #[test]
    fn compact_imports_preserve_reverse_graph_edges() {
        for (caller, source, seed) in [
            (
                "app.rs",
                "use crate::{\n service,\n};\nfn caller() {}",
                "service.rs",
            ),
            (
                "app.py",
                "from . import (\n service,\n)\ndef caller(): pass",
                "service.py",
            ),
            ("app.ts", "export { run } from './service';", "service.ts"),
            (
                "app.js",
                "const client = require('./service');",
                "service.js",
            ),
            (
                "app.go",
                "package app\nimport s \"example.org/service\"",
                "service.go",
            ),
        ] {
            let outline = outline_file(caller, source);
            let header = outline.outline.lines().next().unwrap();
            assert!(
                header.starts_with("imports: ") && header.contains("service"),
                "{caller}"
            );
            let files = Files::from([(caller.into(), source.into()), (seed.into(), String::new())]);
            let outlines = Files::from([(caller.into(), outline.outline)]);
            let hits = expand_graph_neighbors(&[seed.into()], &files, &outlines, "", 1, 1);
            assert_eq!(hits[0].0, caller);
            assert_eq!(hits[0].2, format!("imports:{seed}"));
        }
    }

    #[test]
    fn malformed_syntax_falls_back_and_parser_can_be_reused() {
        for (ext, text) in [
            (".rs", "fn partial( 🦀"),
            (".py", "def partial(:\n   pass"),
            (".ts", "const partial = () => {"),
            (".tsx", "function partial() { return <p>"),
            (".jsx", "function partial() { return <p>"),
            (".go", "func partial() {"),
        ] {
            let path = format!("file{ext}");
            assert!(
                extract(&path, ext, text, &text.lines().collect::<Vec<_>>()).is_none(),
                "{path}"
            );
            assert_eq!(outline_file(&path, text).functions[0].name(), "partial");
        }
        assert_eq!(
            outline_file("file.rs", "fn foo() {}\n// gap").functions[0].end,
            1
        );
    }

    #[test]
    fn runtime_opt_out_uses_regex() -> eyre::Result<()> {
        const KEY: &str = "ZEROGREP_DISABLE_TREESITTER";
        if env::var_os(KEY).is_some_and(|v| !v.is_empty()) {
            let file = outline_file("lib.rs", "fn run() {}\n// gap\nfn other() {}");
            assert_eq!(file.language, "code");
            assert_eq!(file.functions[0].end, 2);
            return Ok(());
        }
        // Set the override only in a child so parallel tests retain their parsers.
        let child = Command::new(env::current_exe()?)
            .arg("--exact")
            .arg(thread::current().name().unwrap())
            .env(KEY, "0")
            .output()?;
        assert!(child.status.success(), "{child:?}");
        Ok(())
    }
}
