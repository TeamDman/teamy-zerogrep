use crate::domain::RootSet;
use crate::domain::TokenBudget;

pub const MAX_DIFF_LINES_PER_COMMIT: usize = 40;
pub const MAX_DIFF_LINE_CHARS: usize = 200;
pub const DEFAULT_MAX_DATA_FILE_BYTES: usize = 32_768;
#[derive(Clone, Debug, facet::Facet)]
pub struct PackConfig {
    pub name: String,
    pub roots: RootSet,
    pub max_tokens: TokenBudget,
    pub include_git_history: bool,
    pub history_code_commits_only: bool,
    pub max_diff_lines_per_commit: usize,
    pub max_diff_line_chars: usize,
    pub max_data_file_bytes: usize,
}

impl PackConfig {
    #[must_use]
    pub fn new(name: String, roots: RootSet) -> Self {
        Self {
            name,
            roots,
            max_tokens: TokenBudget::default(),
            include_git_history: true,
            history_code_commits_only: true,
            max_diff_lines_per_commit: MAX_DIFF_LINES_PER_COMMIT,
            max_diff_line_chars: MAX_DIFF_LINE_CHARS,
            max_data_file_bytes: DEFAULT_MAX_DATA_FILE_BYTES,
        }
    }
}
