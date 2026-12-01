//! Menu contextuel des lignes de Collection et Souhaits (clic droit ou bouton ⋮) : lire, ajouter à la file,
//! ajouter à une playlist locale, ajouter aux / retirer des souhaits, télécharger (un album, ou tous ceux d'un artiste :
//! voir `downloads`),
//! ouvrir sur Bandcamp — sans passer par le lecteur. Dans l'Explorer, le menu d'une ligne d'artiste fait de même,
//! mais ses albums sont d'abord cherchés sur Bandcamp (en arrière-plan) au moment de l'action choisie.
//! Le menu des lignes de l'onglet Téléchargés (`make_local_menu`) est ici aussi : mêmes actions sur des albums déjà sur le disque
//! (lecture sans réseau), plus ouvrir le dossier, retélécharger un album incomplet et supprimer du disque.

use crate::prelude::*;
use std::path::PathBuf;

/// Ce sur quoi porte le menu : un album (ou morceau), tous les éléments d'un artiste dont on connaît déjà les albums
/// (Collection / Souhaits), ou un artiste de l'Explorer, dont les albums ne sont connus qu'en allant les chercher.
pub(crate) enum RowTarget {
    Album {
        url: String,
        title: String,
    },
    Artist {
        name: String,
        urls: Vec<String>,
    },
    /// Artiste d'un résultat de l'Explorer : `url` est sa page Bandcamp. Les albums sont cherchés à l'action.
    RemoteArtist {
        name: String,
        url: String,
    },
}

/// Ouvre le menu : (widget où accrocher le popover, point cliqué dans ce widget, bouton ⋮ de la ligne, cible).
/// Le point est `None` pour le bouton ⋮ (le menu s'ouvre sous le bouton). Le bouton ⋮ sert aussi d'ancre au popover
/// « ajouter à une playlist locale », qui a besoin d'un bouton parent.
pub(crate) type MenuFn = Rc<dyn Fn(&gtk::Widget, Option<(i32, i32)>, &gtk::Button, RowTarget)>;

/// Action du menu des lignes. Posée après coup par `wire_lists` (comme `PlayArtist`).
pub(crate) type RowMenu = Rc<RefCell<Option<MenuFn>>>;

/// Ce sur quoi porte le menu d'une ligne de l'onglet Téléchargés : un album, ou tous les albums téléchargés d'un artiste.
#[derive(Clone)]
pub(crate) enum LocalTarget {
    Album(offline::LocalAlbum),
    Artist { name: String, albums: Vec<offline::LocalAlbum> },
}

/// Ouvre le menu d'une ligne de l'onglet Téléchargés : mêmes paramètres que `MenuFn`, avec une `LocalTarget`.
pub(crate) type LocalMenuFn = Rc<dyn Fn(&gtk::Widget, Option<(i32, i32)>, &gtk::Button, LocalTarget)>;

/// Action du menu des lignes de l'onglet Téléchargés. Posée après coup par `wire_local` (comme `RowMenu`).
pub(crate) type LocalMenu = Rc<RefCell<Option<LocalMenuFn>>>;

/// Détache un popover de son parent une fois fermé (sinon chaque ouverture en laisserait un accroché à la ligne).
pub(crate) fn unparent_when_closed(pop: &gtk::Popover) {
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
}

/// Ajoute une entrée au menu : un clic referme le popover puis lance `f`.
fn menu_item(pop: &gtk::Popover, col: &gtk::Box, label: &str, f: impl Fn() + 'static) -> gtk::Button {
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
    b
}

/// Ajoute `url` aux souhaits Bandcamp, ou l'en retire s'il y est déjà (même logique pour le ♥ de l'en-tête du lecteur
/// et pour les menus contextuels de Collection, Souhaits et Explorer). Le résultat arrive par `Event::Wishlisted`.
/// Renvoie vrai si une requête réseau est partie (l'appelant peut alors griser son bouton jusqu'à cet événement).
pub(crate) fn toggle_wishlist(ui: &Ui, url: String, title: String) -> bool {
    if local::page_kind(&url).is_none() {
        return false;
    }
    let ev_tx = ui.ev_tx.clone();
    let (Some(identity), Some(fan)) = (identity(&ui.state), ui.state.fan.borrow().clone()) else {
        let _ = ev_tx.try_send(Event::Info("Connecte-toi à Bandcamp pour gérer tes souhaits.".into()));
        return false;
    };
    if ui.wish_view.has_url(&url) {
        // Déjà dans les souhaits : on l'en retire.
        spawn_event(&ev_tx, move || {
            let r = bandoxyde::collect::remove_from_wishlist(&url, &identity, fan.id).map(|()| {
                // Cache disque à jour : la synchro incrémentale ne détecte pas les retraits.
                let _ = library::remove_cached(ListKind::Wishlist, fan.id, &url);
                title
            });
            Event::Wishlisted { added: false, url, result: r.map_err(err_text) }
        });
        return true;
    }
    // Déjà connu côté appli : inutile de demander à Bandcamp.
    if ui.col_view.has_url(&url) {
        let _ = ev_tx.try_send(Event::Info("Cet album est déjà dans ta collection.".into()));
        return false;
    }
    spawn_event(&ev_tx, move || {
        let r = bandoxyde::collect::add_to_wishlist(&url, &identity, fan.id).map(|()| title);
        Event::Wishlisted { added: true, url, result: r.map_err(err_text) }
    });
    true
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
    add_local_popover_multi(more, urls, label, ev_tx.clone(), state.clone()).popup();
}

/// Cherche (réseau, en arrière-plan) les albums et singles d'un artiste de l'Explorer, puis lance `f` avec leurs adresses
/// sur le fil de l'interface. Un message informe de la recherche, puis de l'absence de résultat ou de l'erreur.
fn with_artist_urls(name: String, url: String, ev_tx: async_channel::Sender<Event>, f: impl FnOnce(Vec<String>) + 'static) {
    let _ = ev_tx.try_send(Event::Info(format!("Recherche des albums de {name}…")));
    let searched = name.clone();
    spawn_then(
        move || {
            discover::artist_albums(&url, &searched)
                .map(|hits| hits.into_iter().filter(|h| matches!(h.kind, 'a' | 't')).map(|h| h.url).collect::<Vec<_>>())
                .map_err(err_text)
        },
        move |result| match result {
            Some(Ok(urls)) if !urls.is_empty() => f(urls),
            Some(Ok(_)) => {
                let _ = ev_tx.try_send(Event::Info(format!("Aucun album trouvé pour « {name} ».")));
            }
            Some(Err(msg)) => {
                let _ = ev_tx.try_send(Event::Error(format!("Erreur : {msg}")));
            }
            None => {}
        },
    );
}

/// Ce que partagent les entrées des menus : l'interface et les actions de chargement.
#[derive(Clone)]
struct MenuCtx {
    ui: Ui,
    load_url: Rc<dyn Fn(String)>,
    load_artist: Rc<dyn Fn(String, Vec<String>)>,
    enqueue: Rc<dyn Fn(String, Vec<String>)>,
}

/// Construit l'action « ouvrir le menu » des lignes de Collection / Souhaits.
pub(crate) fn make_row_menu(ui: &Ui, act: &Actions) -> MenuFn {
    let Actions { load_url, load_artist, enqueue, .. } = act.clone();
    let ctx = MenuCtx { ui: ui.clone(), load_url, load_artist, enqueue };
    Rc::new(move |parent: &gtk::Widget, point: Option<(i32, i32)>, more: &gtk::Button, target: RowTarget| {
        popup_menu(parent, point, |pop, col| match target {
            RowTarget::Album { url, title } => fill_album_menu(&ctx, pop, col, more, url, title),
            RowTarget::Artist { name, urls } => fill_artist_menu(&ctx, pop, col, more, name, urls),
            RowTarget::RemoteArtist { name, url } => fill_remote_artist_menu(&ctx, pop, col, more, name, url),
        });
    })
}

/// Popover d'un menu de ligne : accroché à `parent`, au point cliqué s'il y en a un (sinon sous le widget) ; `fill` y ajoute les
/// entrées (`menu_item`). Il est détaché de son parent à sa fermeture.
fn popup_menu(parent: &gtk::Widget, point: Option<(i32, i32)>, fill: impl FnOnce(&gtk::Popover, &gtk::Box)) {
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
    fill(&pop, &col);
    pop.set_child(Some(&col));
    unparent_when_closed(&pop);
    pop.popup();
}

/// Construit l'action « ouvrir le menu » des lignes de l'onglet Téléchargés.
pub(crate) fn make_local_menu(ui: &Ui) -> LocalMenuFn {
    let ui = ui.clone();
    Rc::new(move |parent: &gtk::Widget, point: Option<(i32, i32)>, more: &gtk::Button, target: LocalTarget| {
        popup_menu(parent, point, |pop, col| match target {
            LocalTarget::Album(album) => fill_local_album_menu(&ui, pop, col, more, album),
            LocalTarget::Artist { name, albums } => fill_local_artist_menu(&ui, pop, col, more, name, albums),
        });
    })
}

/// Entrées du menu d'un album téléchargé : lire et ajouter à la file (depuis le disque), playlist locale, retélécharger (si des pistes
/// manquent), ouvrir le dossier, ouvrir sur Bandcamp (adresse de la page, d'après l'index) et supprimer du disque.
fn fill_local_album_menu(ui: &Ui, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, album: offline::LocalAlbum) {
    let ui = ui.clone(); // valeur possédée : `glib::clone!` ne s'applique pas à une référence
    let Ui { state, ev_tx, window, .. } = ui.clone();
    let partial = album.is_partial();
    let offline::LocalAlbum { page_url, dir, title, artist, .. } = album;
    menu_item(
        pop,
        col,
        "Lire",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            title,
            #[strong]
            dir,
            move || play_dirs(&ev_tx, title.clone(), vec![dir.clone()])
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            title,
            #[strong]
            dir,
            move || enqueue_dirs(&ev_tx, title.clone(), vec![dir.clone()])
        ),
    );
    if local::page_kind(&page_url).is_some() {
        let label = format!("{artist} – {title}");
        menu_item(
            pop,
            col,
            "Ajouter à une playlist locale…",
            glib::clone!(
                #[strong]
                more,
                #[strong]
                ev_tx,
                #[strong]
                state,
                #[strong]
                page_url,
                move || show_add_popover(&more, vec![page_url.clone()], &label, &ev_tx, &state)
            ),
        );
    }
    if partial {
        menu_item(
            pop,
            col,
            "Retélécharger",
            glib::clone!(
                #[strong]
                ui,
                #[strong]
                page_url,
                move || download_page(&ui, page_url.clone())
            ),
        );
    }
    menu_item(
        pop,
        col,
        "Ouvrir le dossier",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            #[strong]
            dir,
            move || open_folder(Some(window.upcast_ref::<gtk::Window>()), &ev_tx, &dir)
        ),
    );
    if page_url.starts_with("https://") {
        menu_item(
            pop,
            col,
            "Ouvrir sur Bandcamp",
            glib::clone!(
                #[strong]
                window,
                #[strong]
                ev_tx,
                #[strong]
                page_url,
                move || open_in_browser(&window, &page_url, &ev_tx)
            ),
        );
    }
    col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_item(
        pop,
        col,
        "Supprimer du disque…",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || confirm_delete_album(window.upcast_ref::<gtk::Window>(), &ev_tx, &title, &dir)
        ),
    );
}

/// Entrées du menu d'un artiste de l'onglet Téléchargés (tous ses albums téléchargés) : lire, ajouter à la file, playlist locale,
/// ouvrir son dossier, ouvrir sur Bandcamp et tout supprimer du disque.
fn fill_local_artist_menu(ui: &Ui, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, name: String, albums: Vec<offline::LocalAlbum>) {
    let Ui { state, ev_tx, window, .. } = ui.clone();
    let dirs: Vec<PathBuf> = albums.iter().map(|a| a.dir.clone()).collect();
    let urls: Vec<String> = albums.iter().map(|a| a.page_url.clone()).filter(|u| local::page_kind(u).is_some()).collect();
    menu_item(
        pop,
        col,
        "Lire tous les albums",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            dirs,
            move || play_dirs(&ev_tx, name.clone(), dirs.clone())
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            dirs,
            move || enqueue_dirs(&ev_tx, name.clone(), dirs.clone())
        ),
    );
    if !urls.is_empty() {
        let label = format!("{} album(s) de {name}", urls.len());
        menu_item(
            pop,
            col,
            "Ajouter à une playlist locale…",
            glib::clone!(
                #[strong]
                more,
                #[strong]
                ev_tx,
                #[strong]
                state,
                #[strong]
                urls,
                move || show_add_popover(&more, urls.clone(), &label, &ev_tx, &state)
            ),
        );
    }
    // Dossier de l'artiste : le parent de ses albums (le premier si les albums sont répartis dans plusieurs dossiers).
    if let Some(parent) = dirs.first().and_then(|d| d.parent()).map(PathBuf::from) {
        menu_item(
            pop,
            col,
            "Ouvrir le dossier de l'artiste",
            glib::clone!(
                #[strong]
                window,
                #[strong]
                ev_tx,
                move || open_folder(Some(window.upcast_ref::<gtk::Window>()), &ev_tx, &parent)
            ),
        );
    }
    if let Some(first) = albums.iter().map(|a| a.page_url.as_str()).find(|u| u.starts_with("https://")) {
        let page = bandcamp::origin_of(first);
        menu_item(
            pop,
            col,
            "Ouvrir sur Bandcamp",
            glib::clone!(
                #[strong]
                window,
                #[strong]
                ev_tx,
                move || open_in_browser(&window, &page, &ev_tx)
            ),
        );
    }
    col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu_item(
        pop,
        col,
        "Supprimer tous les albums…",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || confirm_delete_artist(window.upcast_ref::<gtk::Window>(), &ev_tx, &name, &dirs)
        ),
    );
}

/// Entrées du menu d'un album ou d'un morceau.
fn fill_album_menu(ctx: &MenuCtx, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, url: String, title: String) {
    let MenuCtx { ui, load_url, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, window, .. } = ui.clone();
    menu_item(
        pop,
        col,
        "Lire",
        glib::clone!(
            #[strong]
            load_url,
            #[strong]
            url,
            move || load_url(url.clone())
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            enqueue,
            #[strong]
            url,
            #[strong]
            title,
            move || enqueue(title.clone(), vec![url.clone()])
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à une playlist locale…",
        glib::clone!(
            #[strong]
            more,
            #[strong]
            ev_tx,
            #[strong]
            state,
            #[strong]
            url,
            move || show_add_popover(&more, vec![url.clone()], &url, &ev_tx, &state)
        ),
    );
    if local::page_kind(&url).is_some() {
        // ♥ : ajoute aux souhaits Bandcamp, ou retire s'il y est déjà. Grisé pour un album déjà possédé.
        let wished = ui.wish_view.has_url(&url);
        let owned = !wished && ui.col_view.has_url(&url);
        let label = if wished { "Retirer des souhaits" } else { "Ajouter aux souhaits" };
        let b = menu_item(
            pop,
            col,
            label,
            glib::clone!(
                #[strong]
                ui,
                #[strong]
                url,
                #[strong]
                title,
                move || {
                    toggle_wishlist(&ui, url.clone(), title.clone());
                }
            ),
        );
        if owned {
            b.set_sensitive(false);
            b.set_tooltip_text(Some("Déjà dans ta collection"));
        }
    }
    menu_item(
        pop,
        col,
        "Télécharger (mp3)",
        glib::clone!(
            #[strong]
            ui,
            #[strong]
            url,
            move || download_page(&ui, url.clone())
        ),
    );
    menu_item(
        pop,
        col,
        "Ouvrir sur Bandcamp",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || open_in_browser(&window, &url, &ev_tx)
        ),
    );
}

/// Entrées du menu d'un artiste de Collection / Souhaits (albums déjà connus).
fn fill_artist_menu(ctx: &MenuCtx, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, name: String, urls: Vec<String>) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, window, .. } = ui.clone();
    menu_item(
        pop,
        col,
        "Lire tous les albums",
        glib::clone!(
            #[strong]
            load_artist,
            #[strong]
            name,
            #[strong]
            urls,
            move || load_artist(name.clone(), urls.clone())
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            enqueue,
            #[strong]
            name,
            #[strong]
            urls,
            move || enqueue(name.clone(), urls.clone())
        ),
    );
    let label = format!("{} album(s) de {name}", urls.len());
    menu_item(
        pop,
        col,
        "Ajouter à une playlist locale…",
        glib::clone!(
            #[strong]
            more,
            #[strong]
            ev_tx,
            #[strong]
            state,
            #[strong]
            urls,
            move || show_add_popover(&more, urls.clone(), &label, &ev_tx, &state)
        ),
    );
    menu_item(
        pop,
        col,
        "Télécharger tous les albums (mp3)",
        glib::clone!(
            #[strong]
            ui,
            #[strong]
            name,
            #[strong]
            urls,
            move || confirm_artist_download(&ui, &name, urls.clone())
        ),
    );
    let page = urls.first().map(|u| bandcamp::origin_of(u)).unwrap_or_default();
    menu_item(
        pop,
        col,
        "Ouvrir sur Bandcamp",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || open_in_browser(&window, &page, &ev_tx)
        ),
    );
}

/// Entrées du menu d'un artiste de l'Explorer : ses albums sont cherchés sur Bandcamp au moment de l'action (`with_artist_urls`).
fn fill_remote_artist_menu(ctx: &MenuCtx, pop: &gtk::Popover, col: &gtk::Box, more: &gtk::Button, name: String, url: String) {
    let MenuCtx { ui, load_artist, enqueue, .. } = ctx.clone();
    let Ui { state, ev_tx, window, .. } = ui.clone();
    menu_item(
        pop,
        col,
        "Lire tous les albums",
        glib::clone!(
            #[strong]
            load_artist,
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                with_artist_urls(
                    name.clone(),
                    url.clone(),
                    ev_tx.clone(),
                    glib::clone!(
                        #[strong]
                        load_artist,
                        #[strong]
                        name,
                        move |urls| load_artist(name, urls)
                    ),
                );
            }
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à la file",
        glib::clone!(
            #[strong]
            enqueue,
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                with_artist_urls(
                    name.clone(),
                    url.clone(),
                    ev_tx.clone(),
                    glib::clone!(
                        #[strong]
                        enqueue,
                        #[strong]
                        name,
                        move |urls| enqueue(name, urls)
                    ),
                );
            }
        ),
    );
    menu_item(
        pop,
        col,
        "Ajouter à une playlist locale…",
        glib::clone!(
            #[strong]
            more,
            #[strong]
            ev_tx,
            #[strong]
            state,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                let show = glib::clone!(
                    #[strong]
                    more,
                    #[strong]
                    ev_tx,
                    #[strong]
                    state,
                    #[strong]
                    name,
                    move |urls: Vec<String>| {
                        let label = format!("{} album(s) de {name}", urls.len());
                        show_add_popover(&more, urls, &label, &ev_tx, &state);
                    }
                );
                with_artist_urls(name.clone(), url.clone(), ev_tx.clone(), show);
            }
        ),
    );
    menu_item(
        pop,
        col,
        "Télécharger tous les albums (mp3)",
        glib::clone!(
            #[strong]
            ui,
            #[strong]
            ev_tx,
            #[strong]
            name,
            #[strong]
            url,
            move || {
                let (ui, artist) = (ui.clone(), name.clone());
                with_artist_urls(name.clone(), url.clone(), ev_tx.clone(), move |urls| confirm_artist_download(&ui, &artist, urls));
            }
        ),
    );
    let page = bandcamp::origin_of(&url);
    menu_item(
        pop,
        col,
        "Ouvrir sur Bandcamp",
        glib::clone!(
            #[strong]
            window,
            #[strong]
            ev_tx,
            move || open_in_browser(&window, &page, &ev_tx)
        ),
    );
}
