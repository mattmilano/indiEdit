pub mod build;
pub mod codec;
pub mod diff;
pub mod disk;
pub mod editorconfig;
pub mod git;
pub mod git_view;
pub mod folding;
pub mod indent;
pub mod markup;
pub mod replace;
pub mod spelling;
pub mod spell_view;
pub mod symbols;
pub mod transforms;
pub mod vim;
mod view;

pub use view::EditorView;
