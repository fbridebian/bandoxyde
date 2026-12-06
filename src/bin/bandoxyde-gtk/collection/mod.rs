//! Onglets Collection et Souhaits : liste virtualisée avec filtre, synchronisation et pochettes,
//! rangée par artiste (ligne dépliable par artiste, ses albums dessous).
//!
//! - `view.rs` : `ListView` (état et modèle de la liste), statut, construction de la page (`update_status`, `build_list_page`) ;
//! - `filters.rs` : entrées du store, filtre texte / lieu / tag, bouton entonnoir (`ListEntry`, `list_entries`, `fold_tags`, `Debounce`,
//!   `FILTER_DEBOUNCE`) ; les champs (`build_filter_fields`), le bouton (`build_filter_button`) et les tests de lieu et de tag
//!   (`artist_location_matches`, `url_tags_match`) sont aussi ceux de l'onglet Flux (`feed_page.rs`) ;
//! - `tree.rs` : regroupement par artiste et arbre artistes → éléments (`Group`, `Node`, `PlayArtist`) ;
//! - `rows.rs` : lignes de la liste (fabrique de widgets, cible du menu contextuel) ;
//! - `workers.rs` : lecteurs de fond des lieux et des tags (threads, cache disque ; `BgRead`, `LocFilter`, `sync_locations`, `sync_tags`,
//!   `is_permanent_page_error`) ; ils lisent les clés de Collection, Souhaits et Flux, dans une même table.
//!
//! `filters`, `tree`, `view` et `workers` sont ré-exportés par glob (`pub(crate) use x::*;`), puis ce module par `prelude.rs` : la liste
//! ci-dessus dit où chaque nom est défini. `rows` n'est pas ré-exporté (usage interne à `collection/`).

mod filters;
mod rows;
mod tree;
mod view;
mod workers;

pub(crate) use filters::*;
pub(crate) use tree::*;
pub(crate) use view::*;
pub(crate) use workers::*;
