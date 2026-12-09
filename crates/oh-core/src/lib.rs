//! Headless core: no UI, no decoding, no threads. Everything here is unit-testable.

pub mod config;
pub mod keymap;
pub mod name;
pub mod nav;
pub mod session;
pub mod vfs;

pub use name::{IMAGE_EXTS, is_hidden, is_image_name, natural_cmp, normalize_nfc, sort_names};
pub use vfs::{Node, NodeId, NodeKind, Vfs};
