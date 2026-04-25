//! Virtual file system and .f filelist support.

mod filelist;
mod vfs;

pub use filelist::{Filelist, FilelistEntry};
pub use vfs::{FileId, Vfs};
