//! Filtres de Collection / Souhaits : entrées du store (avec texte de recherche précalculé), filtre texte + lieu + tag,
//! anti-rebond de saisie et bouton entonnoir.

use super::tree::schedule_regroup;
use crate::prelude::*;

/// Élément du store de Collection / Souhaits : l'élément et ce que les filtres en dérivent (son texte de recherche,
/// `library::search_text`, et la clé de son artiste), calculés une seule fois à l'insertion — le filtre, appelé pour
/// chaque élément à chaque saisie, ne fait alors plus qu'une recherche de sous-chaînes, sans allocation.
/// Se déréférence en `Item`.
pub(crate) struct ListEntry {
    pub(crate) item: Item,
    hay: String,
    /// Clé de l'artiste (`locations::artist_key`) ; `None` si l'élément n'a pas d'adresse exploitable.
    pub(crate) artist_key: Option<String>,
}

impl ListEntry {
    pub(crate) fn new(item: Item) -> Self {
        let hay = library::search_text(&item);
        let artist_key = item.url.as_deref().and_then(locations::artist_key);
        Self { item, hay, artist_key }
    }
}

impl std::ops::Deref for ListEntry {
    type Target = Item;
    fn deref(&self) -> &Item {
        &self.item
    }
}

/// Délai sans frappe avant d'appliquer un filtre texte (Lieu, Tag) : chaque application refiltre toute la liste.
pub(crate) const FILTER_DEBOUNCE: Duration = Duration::from_millis(250);

/// Anti-rebond : `call` n'exécute `f` qu'après `delay` sans nouvel appel (un appel plus récent annule le précédent).
/// Même principe que les autres anti-rebonds de l'interface (compteur de génération), sans garder de `SourceId`.
#[derive(Clone, Default)]
pub(crate) struct Debounce(Rc<Cell<u32>>);

impl Debounce {
    pub(crate) fn call(&self, delay: Duration, f: impl FnOnce() + 'static) {
        let id = self.0.get().wrapping_add(1);
        self.0.set(id);
        let generation = self.0.clone();
        glib::timeout_add_local_once(delay, move || {
            if generation.get() == id {
                f();
            }
        });
    }
}

/// Parcourt un modèle de Collection / Souhaits (le store, ou la liste filtrée) : ses objets, dans l'ordre. Chacun
/// contient un `ListEntry` (`obj.borrow::<ListEntry>()`) ; un objet d'un autre type est ignoré.
pub(crate) fn list_entries<M: glib::prelude::IsA<gtk::gio::ListModel>>(model: &M) -> impl Iterator<Item = glib::BoxedAnyObject> + '_ {
    (0..model.n_items()).filter_map(move |i| model.item(i).and_downcast::<glib::BoxedAnyObject>())
}

/// Filtre du store : recherche libre (sur TOUS les éléments), lieu de l'artiste et tag de l'album, combinés. Les trois
/// requêtes sont lues à chaque évaluation (elles sont déjà passées par `fold`) ; `changed` relance le filtrage.
pub(super) fn build_filter(
    query: &Rc<RefCell<String>>,
    loc_query: &Rc<RefCell<String>>,
    tag_query: &Rc<RefCell<String>>,
    locs: &Rc<LocFilter>,
) -> gtk::CustomFilter {
    gtk::CustomFilter::new({
        let (query, loc_query, tag_query, locs) = (query.clone(), loc_query.clone(), tag_query.clone(), locs.clone());
        move |obj| {
            let (q, lq, tq) = (query.borrow(), loc_query.borrow(), tag_query.borrow());
            if q.is_empty() && lq.is_empty() && tq.is_empty() {
                return true;
            }
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            let e = o.borrow::<ListEntry>();
            library::words_match(&e.hay, q.as_str()) && location_matches(&e, lq.as_str(), &locs) && tag_matches(&e.item, tq.as_str(), &locs)
        }
    })
}

/// Vrai si le lieu de l'artiste de `it` contient tous les mots de la requête (déjà passée par `fold`).
/// Un artiste dont le lieu n'est pas (encore) connu ne correspond pas dès qu'un lieu est demandé.
fn location_matches(e: &ListEntry, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(key) = e.artist_key.as_deref() else { return false };
    let map = locs.map.borrow();
    let Some((_, folded)) = map.get(key) else { return false };
    folded_query.split_whitespace().all(|w| folded.contains(w))
}

/// Tags d'un élément sous la forme stockée en mémoire : passés par `fold`, séparés par des espaces.
pub(crate) fn fold_tags(tags: &[String]) -> String {
    library::fold(&tags.join(" "))
}

/// Vrai si les tags de `it` contiennent tous les mots de la requête (déjà passée par `fold`).
/// Un élément dont les tags ne sont pas (encore) lus ne correspond pas dès qu'un tag est demandé.
fn tag_matches(it: &Item, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(url) = it.url.as_deref() else { return false };
    locs.tags.borrow().get(url).is_some_and(|t| tags::matches(t, folded_query))
}

/// Applique les requêtes de filtre (recherche, lieu, tag) déjà mises à jour : refiltre la liste, regroupe par artiste et
/// remonte les résultats en haut.
pub(super) fn apply_filter(lv: &Rc<ListView>) {
    lv.filter.changed(gtk::FilterChange::Different);
    schedule_regroup(lv); // même si la liste filtrée ne change pas, les artistes se (dé)plient selon le filtre
    if lv.filtered.n_items() > 0 {
        lv.view.scroll_to(0, gtk::ListScrollFlags::NONE, None); // résultats depuis le haut
    }
    update_status(lv);
}

/// Nom de l'icône d'entonnoir : `funnel-symbolic` (Adwaita récent), sinon une icône plus ancienne.
fn filter_icon_name() -> &'static str {
    let theme = gtk::gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
    match theme {
        Some(t) if t.has_icon("funnel-symbolic") => "funnel-symbolic",
        Some(t) if t.has_icon("view-filter-symbolic") => "view-filter-symbolic",
        _ => "edit-find-symbolic",
    }
}

/// Bouton entonnoir + popover (Tag, Lieu, ordre des artistes). Un point s'affiche sur le bouton tant qu'un
/// filtre (tag ou lieu) est actif. Renvoie le conteneur à placer dans la barre (bouton + point).
/// Les champs restent les mêmes objets qu'avant : leurs gestionnaires (`build_list_page`, `wire_lists`) n'ont pas changé.
pub(super) fn build_filter_button(tag: &gtk::Entry, loc: &gtk::Entry, sort_dd: &gtk::DropDown) -> gtk::Overlay {
    let label = |text: &str| {
        let l = gtk::Label::builder().label(text).xalign(0.0).build();
        l.add_css_class("dim-label");
        l.add_css_class("caption");
        l
    };
    let clear_btn = gtk::Button::with_label("Effacer tag et lieu");
    clear_btn.add_css_class("flat");
    clear_btn.set_sensitive(false);
    clear_btn.set_halign(gtk::Align::End);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_width_request(260);
    content.append(&label("Tag"));
    content.append(tag);
    content.append(&label("Lieu"));
    content.append(loc);
    content.append(&label("Ordre des artistes"));
    content.append(sort_dd);
    content.append(&clear_btn);
    let pop = gtk::Popover::builder().child(&content).build();
    let btn = gtk::MenuButton::builder().icon_name(filter_icon_name()).popover(&pop).build();
    btn.add_css_class("flat");
    btn.set_tooltip_text(Some("Filtres : tag, lieu, ordre des artistes"));

    // Point « filtre actif » posé en haut à droite du bouton (ne capte pas les clics).
    let dot = gtk::Image::from_icon_name("media-record-symbolic");
    dot.set_pixel_size(10);
    dot.add_css_class("accent");
    dot.set_halign(gtk::Align::End);
    dot.set_valign(gtk::Align::Start);
    dot.set_margin_top(4);
    dot.set_margin_end(4);
    dot.set_can_target(false);
    dot.set_visible(false);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&btn));
    overlay.add_overlay(&dot);

    let refresh: Rc<dyn Fn()> = Rc::new({
        let (tag, loc, dot, clear_btn, btn) = (tag.clone(), loc.clone(), dot.clone(), clear_btn.clone(), btn.clone());
        move || {
            let active = !tag.text().trim().is_empty() || !loc.text().trim().is_empty();
            dot.set_visible(active);
            clear_btn.set_sensitive(active);
            btn.set_tooltip_text(Some(if active { "Filtres actifs (tag ou lieu)" } else { "Filtres : tag, lieu, ordre des artistes" }));
        }
    });
    for e in [tag, loc] {
        e.connect_changed({
            let refresh = refresh.clone();
            move |_| refresh()
        });
        e.connect_activate({
            let pop = pop.clone();
            move |_| pop.popdown() // Entrée : referme le popover, le filtre est déjà appliqué
        });
    }
    clear_btn.connect_clicked({
        let (tag, loc) = (tag.clone(), loc.clone());
        move |_| {
            tag.set_text("");
            loc.set_text("");
        }
    });
    overlay
}
