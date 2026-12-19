#[derive(Debug, Clone, facet::Facet)]
pub struct Delta {
    pub rev: usize,
    pub changed_files: Vec<String>,
    pub diff_text: String,
    pub tokens: usize,
}

impl Delta {
    #[must_use]
    pub fn render(&self) -> String {
        format!(
            "<delta rev=\"{}\">\n<unified_diff>\n{}\n</unified_diff>\n</delta>",
            self.rev, self.diff_text
        )
    }
}
