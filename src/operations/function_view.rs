use super::focus_pack::estimated_tokens;
use crate::index::FunctionUnit;
use crate::packer::attr;
use facet_value::Value;
use facet_value::value;
use std::fmt::Write;

/// Numbered source shared by the Snap evaluation and Savant confirmation.
#[derive(Debug)]
pub(super) struct FunctionView<'a> {
    pub unit: &'a FunctionUnit,
    kind: String,
    pub source: String,
}

impl<'a> FunctionView<'a> {
    pub fn new(unit: &'a FunctionUnit, lines: &[&str]) -> Self {
        let parent = unit
            .qualname
            .rsplit_once('.')
            .map_or(unit.qualname.as_str(), |(s, _)| s);
        let kind = match unit.kind.as_str() {
            "method" => format!("method of class {parent}"),
            "nested" => format!("function nested inside {parent}"),
            _ => "module-level function".into(),
        };
        let lo = if unit.first > 0 && unit.first <= unit.start {
            unit.first
        } else {
            unit.start
        };
        let mut source = String::new();
        for (i, line) in lines
            .iter()
            .enumerate()
            .take(unit.end)
            .skip(lo.saturating_sub(1))
        {
            let _ = writeln!(source, "{}| {line}", i + 1);
        }
        source.pop();
        Self { unit, kind, source }
    }

    pub fn tokens(&self) -> usize {
        estimated_tokens(&self.source) + 40
    }

    pub fn state(&self, i: usize) -> Value {
        let u = self.unit;
        value!({"id": (format!("u{i}")), "file": (&u.file), "name": (&u.qualname),
                "kind": (&self.kind), "lines": (format!("{}-{}", u.start,u.end)), "source": (&self.source)})
    }

    pub fn who(&self, i: usize) -> String {
        format!(
            "Consider state.functions[{i}] (id u{i}): `{}`, a {} in {}. ",
            self.unit.qualname, self.kind, self.unit.file
        )
    }

    pub fn candidate(&self, i: usize) -> String {
        let u = self.unit;
        format!(
            "<candidate id=\"c{i}\" file=\"{}\" name=\"{}\" kind=\"{}\" lines=\"{}-{}\">\n{}\n</candidate>",
            attr(&u.file),
            attr(&u.qualname),
            attr(&self.kind),
            u.start,
            u.end,
            self.source
        )
    }
}
