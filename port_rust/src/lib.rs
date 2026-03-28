pub mod defs;
pub mod diff;
pub mod fmt_write;
pub mod hints;
pub mod parse;
pub mod rules;
pub mod solver;
pub mod span;
pub mod syntax_tree;

mod format;

pub use format::format_file;

#[derive(Clone, Debug)]
pub struct FmtStyle {
    pub use_native: bool,
}

#[derive(Debug)]
pub struct FmtConfig {
    pub style: FmtStyle,
    pub use_trailing_parens: bool,
    pub use_quoted: bool,
    pub use_wrap: bool,
    pub fill_column: u32,
    pub empty_lines: u32,
    pub defs: defs::FmtDefs,
}
