//! Grouping by artist: `Group` / `Node`, two-level tree (artists → items) and rebuilding
//! after each change of the filtered list.

use crate::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Action of an artist's ▶ button: (name, addresses of their albums). Set afterwards by `wire_lists`.
pub(crate) type PlayArtist = Rc<RefCell<Option<Rc<dyn Fn(String, Vec<String>)>>>>;

/// An artist of Collection / Wishlist: their items (in list order, newest to oldest).
/// The artists are themselves ordered by their most recent item.
pub(crate) struct Group {
    /// Artist name passed through `fold` (grouping key and memory of the expanded artists).
    pub(super) key: String,
    /// Displayed name.
    pub(super) artist: String,
    /// Artist cover: that of their most recent item.
    pub(super) cover: Option<String>,
    pub(super) items: Vec<Item>,
}

/// Content of a tree row: GTK calls `create_func` for *every* row (including items, to know
/// whether they have children), so both levels carry the same object type and are told apart by this `match`.
pub(crate) enum Node {
    Group(Group),
    Item(Item),
}

/// Two-level tree above `groups`: artists, then their items (created on first expansion only).
/// `autoexpand`: all the artists are expanded (active filter), as in the Downloads tab.
pub(super) fn make_tree(groups: &gtk::gio::ListStore, autoexpand: bool) -> gtk::TreeListModel {
    gtk::TreeListModel::new(groups.clone(), false, autoexpand, |obj| {
        let boxed = obj.downcast_ref::<glib::BoxedAnyObject>()?;
        let node = boxed.borrow::<Node>();
        let Node::Group(group) = &*node else { return None }; // an item has no children
        let children = gtk::gio::ListStore::new::<glib::BoxedAnyObject>();
        let rows: Vec<glib::BoxedAnyObject> = group.items.iter().cloned().map(|it| glib::BoxedAnyObject::new(Node::Item(it))).collect();
        children.splice(0, 0, &rows);
        Some(children.upcast())
    })
}

/// Requests a grouping by artist at the next turn of the GTK loop (multiple requests are merged).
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

/// Groups `items` (in list order) by artist. The order of the artists is that of their first item;
/// with `sort_az`, by name (“Unknown artist” at the end).
pub(super) fn group_by_artist(items: impl IntoIterator<Item = Item>, sort_az: bool) -> Vec<Group> {
    let mut order: Vec<Group> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // Artist name as is → group: `fold` (costly) is computed only once per distinct artist, not per item.
    let mut by_raw: HashMap<String, usize> = HashMap::new();
    for it in items {
        let idx = match by_raw.get(&it.artist) {
            Some(&n) => n,
            None => {
                let key = text::fold(it.artist.trim()); // whitespace alone does not make a name: same key as “no artist”
                let n = match index.get(&key) {
                    Some(&n) => n,
                    None => {
                        let artist = if it.artist.trim().is_empty() { "Unknown artist".to_string() } else { it.artist.clone() };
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
    // By default: order of first appearance (last added first). A → Z: by name, “unknown artist” at the end.
    if sort_az {
        order.sort_by(|a, b| (a.key.is_empty(), &a.key).cmp(&(b.key.is_empty(), &b.key)));
    }
    order
}

/// Rebuilds the artists from the filtered list. The order of the artists is that of their first item
/// in the list (Bandcamp: newest to oldest), hence the last purchase / wish first.
/// Without a filter, the artists the user opened stay open; with a filter, all are expanded
/// and the state from before the filter is restored when it is cleared.
fn regroup(lv: &ListView) {
    let filter_active = !lv.query.borrow().is_empty() || !lv.loc_query.borrow().is_empty() || !lv.tag_query.borrow().is_empty();
    let entries: Vec<glib::BoxedAnyObject> = list_entries(&lv.filtered).collect();

    // Signature of the content, computed by reference (without cloning the items): re-runs with no change
    // (reading tags/locations at the pace of `bandcamp::bulk_pause`, sync with nothing new) stop here. Same content as at the last
    // pass: nothing is touched, which avoids collapsing the artists and scrolling the list back up.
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

    // Artists opened by the user: collected only if the previous tree was not expanded automatically.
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
            // Backwards: expanding a row does not shift the ones before it.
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
        lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // order change: start from the top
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
    fn same_artist_merged_ignoring_case_and_accents() {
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
    fn cover_is_the_first_available() {
        let groups = group_by_artist([item("1", "A", None), item("2", "A", Some("b")), item("3", "A", Some("c"))], false);
        assert_eq!(groups[0].cover.as_deref(), Some("b"));
        assert!(group_by_artist([item("1", "A", None)], false)[0].cover.is_none());
    }

    #[test]
    fn empty_artist_shows_unknown_and_groups() {
        let groups = group_by_artist([item("1", "  ", None), item("2", "", None), item("3", " Zoé ", None), item("4", "Zoé", None)], false);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].key.as_str(), groups[0].artist.as_str()), ("", "Unknown artist"));
        assert_eq!(titles(&groups[0]), ["1", "2"]);
        assert_eq!(titles(&groups[1]), ["3", "4"]);
    }

    #[test]
    fn sort_a_to_z_by_name_unknown_artist_last() {
        let groups =
            group_by_artist([item("1", "Bravo", None), item("2", "  ", None), item("3", "alpha", None), item("4", "Charlie", None)], true);
        let names: Vec<&str> = groups.iter().map(|g| g.artist.as_str()).collect();
        assert_eq!(names, ["alpha", "Bravo", "Charlie", "Unknown artist"]);
    }
}
