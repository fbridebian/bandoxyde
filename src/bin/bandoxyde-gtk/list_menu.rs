//! Menu contextuel des lignes de Collection et Souhaits (clic droit ou bouton ⋮) : lire, ajouter à la file,
//! ajouter à une playlist locale, télécharger (un album, ou tous ceux d'un artiste : voir `batch`),
//! ouvrir sur Bandcamp — sans passer par le lecteur.

use crate::prelude::*;

/// Ce sur quoi porte le menu : un album (ou morceau) ou tous les éléments d'un artiste.
pub(crate) enum RowTarget {
    Album { url: String, title: String },
    Artist { name: String, urls: Vec<String> },
}

/// Ouvre le menu : (widget où accrocher le popover, point cliqué dans ce widget, bouton ⋮ de la ligne, cible).
/// Le point est `None` pour le bouton ⋮ (le menu s'ouvre sous le bouton). Le bouton ⋮ sert aussi d'ancre au popover
/// « ajouter à une playlist locale », qui a besoin d'un bouton parent.
pub(crate) type MenuFn = Rc<dyn Fn(&gtk::Widget, Option<(i32, i32)>, &gtk::Button, RowTarget)>;

/// Action du menu des lignes. Posée après coup par `wire_lists` (comme `PlayArtist`).
pub(crate) type RowMenu = Rc<RefCell<Option<MenuFn>>>;

/// Détache un popover de son parent une fois fermé (sinon chaque ouverture en laisserait un accroché à la ligne).
fn unparent_when_closed(pop: &gtk::Popover) {
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
}

/// Ajoute une entrée au menu : un clic referme le popover puis lance `f`.
fn menu_item(pop: &gtk::Popover, col: &gtk::Box, label: &str, f: impl Fn() + 'static) {
    let lbl = gtk::Label::builder().label(label).xalign(0.0).build();
    let b = gtk::Button::builder().child(&lbl).build();
    b.add_css_class("flat");
    b.connect_clicked({
        let pop = pop.clone();
        move |_| {
            pop.popdown();
            f();
        }
    });
    col.append(&b);
}

/// Télécharge l'album `url` en mp3 dans le dossier par défaut, en arrière-plan (un seul téléchargement à la fois,
/// comme le bouton de l'en-tête du lecteur). Le résultat arrive par `Event::Toast`, qui libère aussi `downloading`.
fn download_to_default(url: String, state: &State, ev_tx: &async_channel::Sender<Event>, downloading: &Cell<bool>) {
    if downloading.get() {
        let _ = ev_tx.try_send(Event::Info("Un téléchargement est déjà en cours.".into()));
        return;
    }
    downloading.set(true);
    let _ = ev_tx.try_send(Event::Info("Téléchargement lancé…".into()));
    let identity = state.identity.borrow().clone();
    let ev_tx = ev_tx.clone();
    thread::spawn(move || {
        let r = (|| -> anyhow::Result<String> {
            let root = bandoxyde::config::download_dir();
            if offline::is_downloaded(&url, &root) {
                return Ok(format!("Déjà téléchargé dans {}", root.display()));
            }
            let album = bandcamp::fetch_album_auth(&url, identity.as_deref())?;
            let dir = offline::download_album(&album, &root, identity.as_deref())?;
            Ok(format!("« {} » téléchargé : {} ({} piste(s) mp3)", album.info.title, dir.display(), album.tracks.len()))
        })();
        let _ = ev_tx.send_blocking(Event::Toast(r.map_err(|e| format!("{e:#}"))));
    });
}

/// Ouvre une adresse dans le navigateur par défaut.
fn open_in_browser(window: &adw::ApplicationWindow, uri: &str, ev_tx: &async_channel::Sender<Event>) {
    let ev_tx = ev_tx.clone();
    gtk::UriLauncher::new(uri).launch(Some(window), None::<&gtk::gio::Cancellable>, move |res| {
        if res.is_err() {
            let _ = ev_tx.try_send(Event::Error("Impossible d'ouvrir le lien dans le navigateur.".into()));
        }
    });
}

/// Affiche le popover « ajouter à une playlist locale » pour `urls`, accroché au bouton ⋮ de la ligne.
fn show_add_popover(more: &gtk::Button, urls: Vec<String>, label: &str, ev_tx: &async_channel::Sender<Event>, state: &Rc<State>) {
    let pop = add_local_popover_multi(more, urls, label, ev_tx.clone(), state.clone());
    unparent_when_closed(&pop);
    pop.popup();
}

/// Construit l'action « ouvrir le menu » des lignes de Collection / Souhaits.
pub(crate) fn make_row_menu(ui: &Ui, act: &Actions) -> MenuFn {
    let (state, ev_tx, downloading, window) = (ui.state.clone(), ui.ev_tx.clone(), ui.downloading.clone(), ui.window.clone());
    let ui = ui.clone();
    let Actions { load_url, load_artist, enqueue, .. } = act.clone();
    Rc::new(move |parent: &gtk::Widget, point: Option<(i32, i32)>, more: &gtk::Button, target: RowTarget| {
        let pop = gtk::Popover::new();
        pop.set_parent(parent);
        pop.set_has_arrow(false);
        if let Some((x, y)) = point {
            pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x, y, 1, 1)));
        }
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.set_margin_top(4);
        col.set_margin_bottom(4);
        col.set_margin_start(4);
        col.set_margin_end(4);
        match target {
            RowTarget::Album { url, title } => {
                menu_item(&pop, &col, "Lire", {
                    let (f, url) = (load_url.clone(), url.clone());
                    move || f(url.clone())
                });
                menu_item(&pop, &col, "Ajouter à la file", {
                    let (f, url, title) = (enqueue.clone(), url.clone(), title.clone());
                    move || f(title.clone(), vec![url.clone()])
                });
                menu_item(&pop, &col, "Ajouter à une playlist locale…", {
                    let (more, ev_tx, state, url) = (more.clone(), ev_tx.clone(), state.clone(), url.clone());
                    move || show_add_popover(&more, vec![url.clone()], &url, &ev_tx, &state)
                });
                menu_item(&pop, &col, "Télécharger (mp3)", {
                    let (state, ev_tx, downloading, url) = (state.clone(), ev_tx.clone(), downloading.clone(), url.clone());
                    move || download_to_default(url.clone(), &state, &ev_tx, &downloading)
                });
                menu_item(&pop, &col, "Ouvrir sur Bandcamp", {
                    let (window, ev_tx) = (window.clone(), ev_tx.clone());
                    move || open_in_browser(&window, &url, &ev_tx)
                });
            }
            RowTarget::Artist { name, urls } => {
                menu_item(&pop, &col, "Lire tous les albums", {
                    let (f, name, urls) = (load_artist.clone(), name.clone(), urls.clone());
                    move || f(name.clone(), urls.clone())
                });
                menu_item(&pop, &col, "Ajouter à la file", {
                    let (f, name, urls) = (enqueue.clone(), name.clone(), urls.clone());
                    move || f(name.clone(), urls.clone())
                });
                menu_item(&pop, &col, "Ajouter à une playlist locale…", {
                    let (more, ev_tx, state, urls) = (more.clone(), ev_tx.clone(), state.clone(), urls.clone());
                    let label = format!("{} album(s) de {name}", urls.len());
                    move || show_add_popover(&more, urls.clone(), &label, &ev_tx, &state)
                });
                menu_item(&pop, &col, "Télécharger tous les albums (mp3)", {
                    let (ui, urls) = (ui.clone(), urls.clone());
                    move || start_batch_download(urls.clone(), &ui)
                });
                menu_item(&pop, &col, "Ouvrir sur Bandcamp", {
                    let (window, ev_tx) = (window.clone(), ev_tx.clone());
                    let page = urls.first().map(|u| bandcamp::origin_of(u)).unwrap_or_default();
                    move || open_in_browser(&window, &page, &ev_tx)
                });
            }
        }
        pop.set_child(Some(&col));
        unparent_when_closed(&pop);
        pop.popup();
    })
}
