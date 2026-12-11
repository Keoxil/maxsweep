//! MaxSweep core: fast parallel disk scanner, categorisation and formatting helpers.
//! Everything in this crate is read-only. Nothing here deletes files.

pub mod apps;
pub mod category;
pub mod disk;
pub mod dupes;
pub mod format;
pub mod junk;
pub mod purge;
pub mod scan;
pub mod tmap;
pub mod treemap;

pub use category::Category;
pub use scan::{scan, Item, Leaf, Node, Progress, ScanOptions, ScanResult};
