//! Regroupement par artiste : `Group` / `Node`, arbre à deux niveaux (artistes → éléments) et reconstruction
//! après chaque changement de la liste filtrée.

use crate::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Action du bouton ▶ d'un artiste : (nom, adresses de ses albums). Posée après coup par `wire_lists`.
pub(crate) type PlayArtist = Rc<RefCell<Option<Rc<dyn Fn(String, Vec<String>)>>>>;

/// Un artiste de Collection / Souhaits : ses éléments (dans l'ordre de la liste, du plus récent au plus ancien).
/// Les artistes sont eux-mêmes rangés par leur élément le plus récent.
pub(crate) struct Group {
    /// Nom de l'artiste passé par `fold` (clé de regroupement et mémoire des artistes dépliés).
    pub(super) key: String,
    /// Nom affiché.
    pub(super) artist: String,
    /// Pochette de l'artiste : celle de son élément le plus récent.
    pub(super) cover: Option<String>,
    pub(super) items: Vec<Item>,
}

/// Contenu d'une ligne de l'arbre : GTK appelle `create_func` pour *chaque* ligne (y compris les éléments, pour savoir
/// s'ils ont des enfants), donc les deux niveaux portent le même type d'objet et on les distingue par ce `match`.
pub(crate) enum Node {
    Group(Group),
    Item(Item),
}

/// Arbre à deux niveaux au-dessus de `groups` : artistes, puis leurs éléments (créés au premier dépliage seulement).
/// `autoexpand` : tous les artistes sont dépliés (filtre actif), comme dans l'onglet Téléchargés.
pub(super) fn make_tree(groups: &gtk::gio::ListStore, autoexpand: bool) -> gtk::TreeListModel {
    gtk::TreeListModel::new(groups.clone(), false, autoexpand, |obj| {
        let boxed = obj.downcast_ref::<glib::BoxedAnyObject>()?;
        let node = boxed.borrow::<Node>();
        let Node::Group(group) = &*node else { return None }; // un élément n'a pas d'enfants
        let children = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
        let rows: Vec<glib::BoxedAnyObject> = group.items.iter().cloned().map(|it| glib::BoxedAnyObject::new(Node::Item(it))).collect();
        children.splice(0, 0, &rows);
        Some(children.upcast())
    })
}

/// Demande un regroupement par artiste au prochain tour de la boucle GTK (les demandes multiples sont fusionnées).
pub(super) fn schedule_regroup(lv: &Rc<ListView>) {
    if lv.regroup_pending.replace(true) {
        return;
    }
    let lv = lv.clone();
    glib::idle_add_local_once(move || {
        lv.regroup_pending.set(false);
        regroup(&lv);
    });
}

/// Regroupe `items` (dans l'ordre de la liste) par artiste. L'ordre des artistes est celui de leur premier élément ;
/// avec `sort_az`, par nom (« Artiste inconnu » à la fin).
pub(super) fn group_by_artist(items: impl IntoIterator<Item = Item>, sort_az: bool) -> Vec<Group> {
    let mut order: Vec<Group> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // Nom d'artiste tel quel → groupe : `fold` (coûteux) n'est calculé qu'une fois par artiste distinct, pas par élément.
    let mut by_raw: HashMap<String, usize> = HashMap::new();
    for it in items {
        let idx = match by_raw.get(&it.artist) {
            Some(&n) => n,
            None => {
                let key = library::fold(it.artist.trim()); // les espaces seuls ne font pas un nom : même clé que « sans artiste »
                let n = match index.get(&key) {
                    Some(&n) => n,
                    None => {
                        let artist = if it.artist.trim().is_empty() { "Artiste inconnu".to_string() } else { it.artist.clone() };
                        order.push(Group { key: key.clone(), artist, cover: None, items: vec![] });
                        index.insert(key, order.len() - 1);
                        order.len() - 1
                    }
                };
                by_raw.insert(it.artist.clone(), n);
                n
            }
        };
        let g = &mut order[idx];
        if g.cover.is_none() {
            g.cover = it.art_url.clone();
        }
        g.items.push(it);
    }
    // Par défaut : ordre de première apparition (dernier ajout en tête). A → Z : par nom, « artiste inconnu » à la fin.
    if sort_az {
        order.sort_by(|a, b| (a.key.is_empty(), &a.key).cmp(&(b.key.is_empty(), &b.key)));
    }
    order
}

/// Reconstruit les artistes à partir de la liste filtrée. L'ordre des artistes est celui de leur premier élément
/// dans la liste (Bandcamp : du plus récent au plus ancien), donc le dernier achat / souhait en tête.
/// Sans filtre, les artistes ouverts par l'utilisateur le restent ; avec un filtre, tous sont dépliés
/// et l'état d'avant le filtre est retrouvé quand on l'efface.
fn regroup(lv: &ListView) {
    let filter_active = !lv.query.borrow().is_empty() || !lv.loc_query.borrow().is_empty() || !lv.tag_query.borrow().is_empty();
    let entries: Vec<glib::BoxedAnyObject> = list_entries(&lv.filtered).collect();

    // Signature du contenu, calculée par référence (sans cloner les éléments) : les relances sans changement
    // (lecture des tags/lieux à la cadence de `bandcamp::bulk_pause`, synchro sans nouveauté) s'arrêtent ici. Même contenu qu'au dernier
    // passage : on ne touche à rien, ce qui évite de replier les artistes et de remonter la liste.
    let mut hasher = DefaultHasher::new();
    filter_active.hash(&mut hasher);
    lv.sort_az.get().hash(&mut hasher);
    for obj in &entries {
        let e = obj.borrow::<ListEntry>();
        (&e.url, &e.title, &e.artist, &e.art_url).hash(&mut hasher);
    }
    let sig = hasher.finish();
    if sig == lv.last_sig.get() {
        update_status(lv);
        return;
    }
    lv.last_sig.set(sig);

    let order = group_by_artist(entries.iter().map(|obj| obj.borrow::<ListEntry>().item.clone()), lv.sort_az.get());

    // Artistes ouverts par l'utilisateur : relevés seulement si l'arbre précédent n'était pas déplié d'office.
    if !lv.tree_autoexpanded.get() {
        let old = lv.tree.borrow().clone();
        let mut open = lv.open.borrow_mut();
        open.clear();
        for i in 0..old.n_items() {
            let Some(row) = old.row(i) else { continue };
            if row.depth() == 0 && row.is_expanded() {
                if let Some(o) = row.item().and_downcast::<glib::BoxedAnyObject>() {
                    if let Node::Group(g) = &*o.borrow::<Node>() {
                        open.insert(g.key.clone());
                    }
                }
            }
        }
    }

    lv.selection.set_model(None::<&gtk::TreeListModel>);
    let objs: Vec<glib::BoxedAnyObject> = order.into_iter().map(|g| glib::BoxedAnyObject::new(Node::Group(g))).collect();
    lv.groups.splice(0, lv.groups.n_items(), &objs);
    let tree = make_tree(&lv.groups, filter_active);
    if !filter_active {
        let open = lv.open.borrow();
        if !open.is_empty() {
            // À l'envers : déplier une ligne ne décale pas celles qui la précèdent.
            for i in (0..tree.n_items()).rev() {
                let Some(row) = tree.row(i) else { continue };
                if let Some(o) = row.item().and_downcast::<glib::BoxedAnyObject>() {
                    if matches!(&*o.borrow::<Node>(), Node::Group(g) if open.contains(&g.key)) {
                        row.set_expanded(true);
                    }
                }
            }
        }
    }
    lv.selection.set_model(Some(&tree));
    if lv.scroll_reset.replace(false) && tree.n_items() > 0 {
        lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // changement d'ordre : on repart du haut
    }
    *lv.tree.borrow_mut() = tree;
    lv.tree_autoexpanded.set(filter_active);
    update_status(lv);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, artist: &str, art: Option<&str>) -> Item {
        Item { title: title.into(), artist: artist.into(), url: None, kind: ItemKind::Album, art_url: art.map(String::from) }
    }

    fn titles(g: &Group) -> Vec<&str> {
        g.items.iter().map(|i| i.title.as_str()).collect()
    }

    #[test]
    fn same_artist_is_merged_ignoring_case_and_accents() {
        let groups = group_by_artist([item("1", "Zoé", None), item("2", "Bob", None), item("3", "zoe", None)], false);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].key.as_str(), groups[0].artist.as_str()), ("zoe", "Zoé"));
        assert_eq!(titles(&groups[0]), ["1", "3"]);
        assert_eq!(titles(&groups[1]), ["2"]);
    }

    #[test]
    fn artists_follow_the_order_of_their_first_item() {
        let groups = group_by_artist([item("1", "B", None), item("2", "A", None), item("3", "B", None)], false);
        let names: Vec<&str> = groups.iter().map(|g| g.artist.as_str()).collect();
        assert_eq!(names, ["B", "A"]);
    }

    #[test]
    fn cover_is_the_first_available_one() {
        let groups = group_by_artist([item("1", "A", None), item("2", "A", Some("b")), item("3", "A", Some("c"))], false);
        assert_eq!(groups[0].cover.as_deref(), Some("b"));
        assert!(group_by_artist([item("1", "A", None)], false)[0].cover.is_none());
    }

    #[test]
    fn blank_artist_is_shown_as_unknown_and_grouped_together() {
        let groups = group_by_artist([item("1", "  ", None), item("2", "", None), item("3", " Zoé ", None), item("4", "Zoé", None)], false);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].key.as_str(), groups[0].artist.as_str()), ("", "Artiste inconnu"));
        assert_eq!(titles(&groups[0]), ["1", "2"]);
        assert_eq!(titles(&groups[1]), ["3", "4"]);
    }

    #[test]
    fn sort_az_orders_by_name_with_unknown_artist_last() {
        let groups =
            group_by_artist([item("1", "Bravo", None), item("2", "  ", None), item("3", "alpha", None), item("4", "Charlie", None)], true);
        let names: Vec<&str> = groups.iter().map(|g| g.artist.as_str()).collect();
        assert_eq!(names, ["alpha", "Bravo", "Charlie", "Artiste inconnu"]);
    }
}
