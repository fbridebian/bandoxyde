//! Collection and Wishlist tabs: virtualized list with filter, synchronization and covers,
//! arranged by artist (one expandable row per artist, their albums below).
//!
//! - `view.rs`: `ListView` (list state and model), status, page construction (`update_status`, `build_list_page`);
//! - `filters.rs`: store entries, text / location / tag filter, funnel button (`ListEntry`, `list_entries`, `fold_tags`, `Debounce`,
//!   `FILTER_DEBOUNCE`); the fields (`build_filter_fields`), the button (`build_filter_button`) and the location and tag tests
//!   (`artist_location_matches`, `url_tags_match`) are also those of the Feed tab (`feed_page/`);
//! - `tree.rs`: grouping by artist and artists → items tree (`Group`, `Node`, `PlayArtist`);
//! - `rows.rs`: list rows (widget factory, context menu target);
//! - `workers.rs`: background readers of locations and tags (threads, disk cache; `BgRead`, `LocFilter`, `sync_locations`,
//!   `sync_tags`); they read the keys of Collection, Wishlist and Feed, into a single table. The disk cache of that table is read in a
//!   thread at startup (`read_cached_tables`, then `LocFilter::merge_cached` on `Event::CachesLoaded`): the interface is built with empty tables. Their “permanent failure” test,
//!   `is_permanent_page_error`, is in `common.rs`.
//!
//! `filters`, `tree`, `view` and `workers` are re-exported by glob (`pub(crate) use x::*;`), then this module by `prelude.rs`: the list
//! above says where each name is defined. `rows` is not re-exported (internal use within `collection/`).

mod filters;
mod rows;
mod tree;
mod view;
mod workers;

pub(crate) use filters::*;
pub(crate) use tree::*;
pub(crate) use view::*;
pub(crate) use workers::*;
