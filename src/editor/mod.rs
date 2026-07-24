mod buffer;
pub mod diff;
pub mod folding;
pub mod markup;
pub mod symbols;
pub mod transforms;
mod view;

pub use buffer::TextBuffer;
pub use view::EditorView;
