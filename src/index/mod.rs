//! Local search candidates and deterministic, line-addressable repository outlines.

// Each literal is compiled once, even when used in a parallel scan.
macro_rules! pattern {
    ($source:literal) => {{
        static RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($source).expect("valid index regex"));
        &*RE
    }};
}

mod file_outline;
mod function_unit;
pub mod graph;
pub mod lexical;
pub mod outline_code;
#[cfg(feature = "treesitter")]
mod outline_ts;
mod repo_view;
pub mod skeleton;

pub use file_outline::*;
pub use function_unit::*;
pub use graph::*;
pub use lexical::*;
pub use outline_code::*;
pub use repo_view::*;
pub use skeleton::*;
