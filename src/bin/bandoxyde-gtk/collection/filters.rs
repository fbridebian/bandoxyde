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
    /// Enveloppe un élément avec son texte de recherche normalisé et la clé de son artiste, calculés une seule fois.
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
    /// Exécute `f` après `delay`, sauf si `call` est rappelé entre-temps : seul le dernier appel compte.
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
    gtk::CustomFilter::new(glib::clone!(
        #[strong]
        query,
        #[strong]
        loc_query,
        #[strong]
        tag_query,
        #[strong]
        locs,
        move |obj| {
            let (q, lq, tq) = (query.borrow(), loc_query.borrow(), tag_query.borrow());
            if q.is_empty() && lq.is_empty() && tq.is_empty() {
                return true;
            }
            let Some(o) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return true };
            entry_matches(&o.borrow::<ListEntry>(), q.as_str(), lq.as_str(), tq.as_str(), &locs)
        }
    ))
}

/// Vrai si `e` satisfait à la fois la recherche libre, le lieu et le tag (requêtes déjà passées par `fold`, vides = sans condition).
fn entry_matches(e: &ListEntry, query: &str, loc_query: &str, tag_query: &str, locs: &LocFilter) -> bool {
    text::words_match(&e.hay, query) && location_matches(e, loc_query, locs) && tag_matches(&e.item, tag_query, locs)
}

/// Vrai si le lieu de l'artiste de `it` contient tous les mots de la requête (déjà passée par `fold`).
/// Un artiste dont le lieu n'est pas (encore) connu ne correspond pas dès qu'un lieu est demandé.
fn location_matches(e: &ListEntry, folded_query: &str, locs: &LocFilter) -> bool {
    artist_location_matches(e.artist_key.as_deref(), folded_query, locs)
}

/// Vrai si le lieu de l'artiste de clé `artist_key` (`locations::artist_key`) contient tous les mots de la requête (déjà passée par
/// `fold`). Sans clé, ou si le lieu n'est pas (encore) lu : aucune correspondance dès qu'un lieu est demandé. Partagé avec le Flux.
pub(crate) fn artist_location_matches(artist_key: Option<&str>, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(key) = artist_key else { return false };
    let map = locs.map.borrow();
    let Some((_, folded)) = map.get(key) else { return false };
    folded_query.split_whitespace().all(|w| folded.contains(w))
}

/// Tags d'un élément sous la forme stockée en mémoire : passés par `fold`, séparés par des espaces.
pub(crate) fn fold_tags(tags: &[String]) -> String {
    text::fold(&tags.join(" "))
}

/// Vrai si les tags de `it` contiennent tous les mots de la requête (déjà passée par `fold`).
/// Un élément dont les tags ne sont pas (encore) lus ne correspond pas dès qu'un tag est demandé.
fn tag_matches(it: &Item, folded_query: &str, locs: &LocFilter) -> bool {
    url_tags_match(it.url.as_deref(), folded_query, locs)
}

/// Vrai si les tags de la page `url` contiennent tous les mots de la requête (déjà passée par `fold`). Sans adresse, ou si les tags
/// ne sont pas (encore) lus : aucune correspondance dès qu'un tag est demandé. Partagé avec le Flux.
pub(crate) fn url_tags_match(url: Option<&str>, folded_query: &str, locs: &LocFilter) -> bool {
    if folded_query.is_empty() {
        return true;
    }
    let Some(url) = url else { return false };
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

/// Champs de filtre communs à Collection, Souhaits et Flux, avec leurs info-bulles : `(recherche, lieu, tag)`. `placeholder` dit ce que la
/// recherche parcourt. Lieu et tag se placent dans `build_filter_button`, la recherche reste dans la barre de la page.
pub(crate) fn build_filter_fields(placeholder: &str) -> (gtk::SearchEntry, gtk::Entry, gtk::Entry) {
    let search = gtk::SearchEntry::builder().placeholder_text(placeholder).hexpand(true).build();
    let loc = gtk::Entry::builder().placeholder_text("Lieu…").hexpand(true).build();
    loc.set_tooltip_text(Some(
        "Filtrer par lieu de l'artiste (ex. « France », « Berlin »). Les lieux sont lus sur la page de chaque artiste.",
    ));
    let tag = gtk::Entry::builder().placeholder_text("Tag…").hexpand(true).build();
    tag.set_tooltip_text(Some("Filtrer par tag de l'album (ex. « ambient », « jazz »). Les tags sont lus sur la page de chaque album : c'est long la première fois."));
    (search, loc, tag)
}

/// Bouton entonnoir + popover (Tag, Lieu, et l'ordre des artistes si `sort_dd` est donné : le Flux n'en a pas). Un point s'affiche
/// sur le bouton tant qu'un filtre (tag ou lieu) est actif. Renvoie le conteneur à placer dans la barre (bouton + point).
/// Les champs viennent de `build_filter_fields` : le popover les reçoit en paramètres, sans les créer.
pub(crate) fn build_filter_button(tag: &gtk::Entry, loc: &gtk::Entry, sort_dd: Option<&gtk::DropDown>) -> gtk::Overlay {
    let idle_tip = if sort_dd.is_some() { "Filtres : tag, lieu, ordre des artistes" } else { "Filtres : tag, lieu" };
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
    if let Some(sort_dd) = sort_dd {
        content.append(&label("Ordre des artistes"));
        content.append(sort_dd);
    }
    content.append(&clear_btn);
    let pop = gtk::Popover::builder().child(&content).build();
    let btn = gtk::MenuButton::builder().icon_name(filter_icon_name()).popover(&pop).build();
    btn.add_css_class("flat");
    btn.set_tooltip_text(Some(idle_tip));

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

    let refresh: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[strong]
        tag,
        #[strong]
        loc,
        #[strong]
        dot,
        #[strong]
        clear_btn,
        #[strong]
        btn,
        move || {
            let active = !tag.text().trim().is_empty() || !loc.text().trim().is_empty();
            dot.set_visible(active);
            clear_btn.set_sensitive(active);
            btn.set_tooltip_text(Some(if active { "Filtres actifs (tag ou lieu)" } else { idle_tip }));
        }
    ));
    for e in [tag, loc] {
        e.connect_changed(glib::clone!(
            #[strong]
            refresh,
            move |_| refresh()
        ));
        // Entrée : referme le popover, le filtre est déjà appliqué.
        e.connect_activate(glib::clone!(
            #[strong]
            pop,
            move |_| pop.popdown()
        ));
    }
    clear_btn.connect_clicked(glib::clone!(
        #[strong]
        tag,
        #[strong]
        loc,
        move |_| {
            tag.set_text("");
            loc.set_text("");
        }
    ));
    overlay
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://zoe.bandcamp.com/album/etoile";

    fn entry(title: &str, artist: &str, url: Option<&str>) -> ListEntry {
        ListEntry::new(Item {
            title: title.into(),
            artist: artist.into(),
            url: url.map(String::from),
            kind: ItemKind::Album,
            art_url: None,
        })
    }

    /// Table avec le lieu de l'artiste de `URL` et les tags de `URL`.
    fn locs(place: Option<&str>, tags: Option<&str>) -> LocFilter {
        let key = locations::artist_key(URL).unwrap();
        let map = place.map(|p| (key, (p.to_string(), text::fold(p)))).into_iter().collect();
        let tags = tags.map(|t| (URL.to_string(), text::fold(t))).into_iter().collect();
        LocFilter::new(map, tags)
    }

    #[test]
    fn fold_tags_retire_les_accents_et_joint_par_des_espaces() {
        assert_eq!(fold_tags(&["Électro".to_string(), "Ambient".to_string()]), "electro ambient");
    }

    #[test]
    fn requetes_vides_acceptent_tout() {
        let e = entry("Étoile", "Zoé", None);
        assert!(entry_matches(&e, "", "", "", &locs(None, None)));
    }

    #[test]
    fn requete_texte_exige_chaque_mot_dans_titre_ou_artiste_sans_accents() {
        let e = entry("Étoile", "Zoé", Some(URL));
        let l = locs(None, None);
        assert!(entry_matches(&e, "zoe etoile", "", "", &l));
        assert!(entry_matches(&e, "toil", "", "", &l));
        assert!(!entry_matches(&e, "zoe lune", "", "", &l));
    }

    #[test]
    fn requete_de_lieu_exige_un_lieu_connu_correspondant() {
        let e = entry("Étoile", "Zoé", Some(URL));
        assert!(entry_matches(&e, "", "paris", "", &locs(Some("Paris, France"), None)));
        assert!(entry_matches(&e, "", "paris france", "", &locs(Some("Paris, France"), None)));
        assert!(!entry_matches(&e, "", "berlin", "", &locs(Some("Paris, France"), None)));
        // Lieu pas encore lu, ou élément sans adresse exploitable : aucune correspondance dès qu'un lieu est demandé.
        assert!(!entry_matches(&e, "", "paris", "", &locs(None, None)));
        assert!(!entry_matches(&entry("Étoile", "Zoé", None), "", "paris", "", &locs(Some("Paris"), None)));
    }

    #[test]
    fn requete_de_tag_exige_des_tags_lus_correspondants() {
        let e = entry("Étoile", "Zoé", Some(URL));
        assert!(entry_matches(&e, "", "", "drone", &locs(None, Some("Ambient Drone"))));
        assert!(!entry_matches(&e, "", "", "jazz", &locs(None, Some("Ambient Drone"))));
        // Tags pas encore lus : aucune correspondance dès qu'un tag est demandé.
        assert!(!entry_matches(&e, "", "", "drone", &locs(None, None)));
    }

    #[test]
    fn les_trois_filtres_doivent_tenir_ensemble() {
        let e = entry("Étoile", "Zoé", Some(URL));
        let l = locs(Some("Paris"), Some("ambient"));
        assert!(entry_matches(&e, "zoe", "paris", "ambient", &l));
        assert!(!entry_matches(&e, "lune", "paris", "ambient", &l));
        assert!(!entry_matches(&e, "zoe", "lyon", "ambient", &l));
        assert!(!entry_matches(&e, "zoe", "paris", "jazz", &l));
    }
}
