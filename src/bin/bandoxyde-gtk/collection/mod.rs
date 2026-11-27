//! Onglets Collection et Souhaits : liste virtualisée avec filtre, synchronisation et pochettes,
//! rangée par artiste (ligne dépliable par artiste, ses albums dessous).
//!
//! - `view.rs` : `ListView` (état et modèle de la liste), statut, construction de la page ;
//! - `filters.rs` : entrées du store, filtre texte / lieu / tag, bouton entonnoir ;
//! - `tree.rs` : regroupement par artiste et arbre artistes → éléments ;
//! - `rows.rs` : lignes de la liste (fabrique de widgets, cible du menu contextuel) ;
//! - `workers.rs` : lecteurs de fond des lieux et des tags (threads, cache disque).

mod filters;
mod rows;
mod tree;
mod view;
mod workers;

pub(crate) use filters::*;
pub(crate) use tree::*;
pub(crate) use view::*;
pub(crate) use workers::*;
