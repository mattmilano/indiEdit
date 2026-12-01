//! Language servers: completion, diagnostics, navigation, and refactoring
//! from the same servers VS Code, Kate, and Neovim use (rust-analyzer,
//! clangd, pyright, gopls, ...), spoken to over the Language Server Protocol.

pub mod protocol;
pub mod servers;
pub mod client;
pub mod manager;
pub mod completion;
pub mod hover;
pub mod actions;
pub mod signature;

pub use manager::manager;
