//! Sổ tay lỗi (RAG đơn giản, chưa dùng cơ sở dữ liệu vector): sổ gốc đi kèm app + sổ của người dùng.

pub mod model;
pub mod search;
pub mod store;

pub use model::{CURRENT_SCHEMA, Entry, NotebookFile, Status, validate};
pub use search::{Match, MatchKind, find, match_one};
pub use store::{
    ImportResult, Notebook, NotebookState, OpResult, Origin, WorkedConfirmation, base_entries,
};
