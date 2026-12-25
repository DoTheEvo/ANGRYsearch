//! Search core shared by every ANGRYsearch front end.

pub mod areas;
pub mod config;
pub mod filter;
pub mod fold;
pub mod fscrypt;
pub mod index;
pub mod mounts;
pub mod scan;
pub mod search;
pub mod sort;
pub mod store;
pub mod timer;

pub use areas::{Access, Area, State};
pub use config::Config;
pub use filter::Filter;
pub use index::{Index, Kind};
pub use scan::{ScanOptions, ScanReport, scan};
pub use search::{Hits, Query, QueryError, SearchBy};
pub use sort::{Order, SortBy};
