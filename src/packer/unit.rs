use super::CODE_EXTS;
use super::DOC_EXTS;
use super::MANIFEST_NAMES;
use super::T1;
use super::T2;
use super::T3;
use super::T4;
use super::T5;
use super::classify;
use super::extension;
use super::render_file;

#[derive(Debug)]
pub(super) struct Unit {
    pub tier: &'static str,
    pub path: String,
    pub text: String,
    pub bucket: Option<&'static str>,
    pub time: i64,
    pub priority: u8,
}

impl Unit {
    pub fn file(path: &str, rel: &str, contents: &str, extra: bool) -> Self {
        let class = classify(rel);
        let label = match class {
            T1 => "docs",
            T3 => "test",
            _ => "source",
        };
        let label = if extra {
            format!("extra-{label}")
        } else {
            label.into()
        };
        let ext = extension(rel);
        let code = CODE_EXTS.contains(&ext.as_str());
        let manifest = MANIFEST_NAMES.contains(&rel.rsplit('/').next().unwrap_or_default());
        let (bucket, priority) = match class {
            _ if extra => (
                Some("extra_files"),
                if !code {
                    5
                } else if class == T3 {
                    6
                } else {
                    7
                },
            ),
            T3 => (Some("tests"), 2),
            T1 if DOC_EXTS.contains(&ext.as_str()) => (Some("docs"), 3),
            T2 if !code && !manifest => (Some("data_files"), 4),
            _ => (None, 0),
        };
        Self {
            tier: if extra { T5 } else { class },
            path: path.into(),
            text: render_file(path, &label, contents),
            bucket,
            time: 0,
            priority,
        }
    }
    pub fn commit((time, text): (i64, String), extra: bool) -> Self {
        Self {
            tier: if extra { T5 } else { T4 },
            path: String::new(),
            text,
            bucket: Some(if extra { "extra_commits" } else { "commits" }),
            time,
            priority: u8::from(extra),
        }
    }
    pub fn frame(text: String) -> Self {
        Self {
            tier: "",
            path: String::new(),
            text,
            bucket: None,
            time: 0,
            priority: 0,
        }
    }
}
