#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HeadStatus {
    Commit(String),
    NotGitRepo,
    UnbornHead,
    GitError(String),
}
