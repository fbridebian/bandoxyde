//! Onglet Local : playlists locales (fichier JSON), création, renommage, réorganisation.

use crate::prelude::*;

/// Onglet « Local » : playlists locales (disponibles sans connexion Bandcamp).
pub(crate) struct LocalView {
    pub(crate) page: gtk::ScrolledWindow,
    pub(crate) list_box: gtk::ListBox,
    pub(crate) status: gtk::Label,
    pub(crate) new_entry: gtk::Entry,
    pub(crate) create_btn: gtk::Button,
}

pub(crate) fn build_local_page() -> LocalView {
    let new_entry = gtk::Entry::builder().placeholder_text("Nom de la nouvelle playlist…").hexpand(true).build();
    let create_btn = gtk::Button::with_label("Créer");
    create_btn.add_css_class("suggested-action");
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&new_entry);
    top.append(&create_btn);
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    status.add_css_class("caption");
    let list_box = gtk::ListBox::new();
    list_box.add_css_class("boxed-list");
    list_box.set_selection_mode(gtk::SelectionMode::None);
    let placeholder = gtk::Label::new(Some("Aucune playlist locale.\nCharge un album ou un morceau, puis « + » pour l\'ajouter ici."));
    placeholder.add_css_class("dim-label");
    placeholder.set_wrap(true);
    placeholder.set_margin_top(48);
    placeholder.set_margin_bottom(48);
    list_box.set_placeholder(Some(&placeholder));
    let scrolled = gtk::ScrolledWindow::builder().vexpand(true).child(&list_box).build();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    col.append(&top);
    col.append(&status);
    col.append(&scrolled);
    let clamp =
        adw::Clamp::builder().maximum_size(720).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).child(&col).build();
    let page = gtk::ScrolledWindow::builder().vexpand(true).child(&clamp).build();
    LocalView { page, list_box, status, new_entry, create_btn }
}

/// Popover « ajouter à une playlist locale » : choisir une playlist existante ou en
/// créer une (champ), puis ajout en arrière-plan (la page est relue pour l\'aperçu).
pub(crate) fn add_local_popover(parent: &gtk::Button, url: String, ev_tx: async_channel::Sender<Event>, state: Rc<State>) -> gtk::Popover {
    let pop = gtk::Popover::new();
    pop.set_parent(parent);
    pop.set_autohide(true);

    let title = gtk::Label::builder().xalign(0.0).build();
    title.add_css_class("heading");
    title.set_label("Ajouter à une playlist locale");
    let url_lbl = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    url_lbl.add_css_class("dim-label");
    url_lbl.add_css_class("caption");
    url_lbl.set_label(&url);
    url_lbl.set_tooltip_text(Some(&url));

    let names: Vec<String> = local::load().map(|db| db.playlists.iter().map(|p| p.name.clone()).collect()).unwrap_or_default();
    let strs: Vec<&str> = names.iter().map(String::as_str).collect();
    let model = gtk::StringList::new(&strs);
    let combo = adw::ComboRow::builder().title("Playlist existante").model(&model).build();
    if !names.is_empty() {
        combo.set_selected(0);
    }
    let new_entry = gtk::Entry::builder().placeholder_text("…ou nouveau nom").width_request(170).build();
    let new_row = adw::ActionRow::builder().title("Nouvelle playlist").build();
    new_row.add_suffix(&new_entry);
    let rows = gtk::ListBox::new();
    rows.add_css_class("boxed-list");
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.append(&combo);
    rows.append(&new_row);

    let add_btn = gtk::Button::with_label("Ajouter");
    add_btn.add_css_class("suggested-action");
    add_btn.add_css_class("pill");
    let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    btn_row.set_halign(gtk::Align::End);
    btn_row.append(&add_btn);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&title);
    content.append(&url_lbl);
    content.append(&rows);
    content.append(&btn_row);
    pop.set_child(Some(&content));

    add_btn.connect_clicked({
        let (pop, new_entry, combo, names, ev_tx, state, url) = (pop.clone(), new_entry, combo, names, ev_tx, state, url);
        move |_| {
            pop.popdown();
            let typed = new_entry.text().trim().to_string();
            let name = if !typed.is_empty() {
                typed
            } else {
                let sel = combo.selected();
                if sel == gtk::INVALID_LIST_POSITION || (sel as usize) >= names.len() {
                    let _ = ev_tx.try_send(Event::Local(Err("Choisis une playlist ou un nouveau nom.".to_string())));
                    return;
                }
                names[sel as usize].clone()
            };
            let identity = state.identity.borrow().clone();
            let ev_tx2 = ev_tx.clone();
            let url2 = url.clone();
            thread::spawn(move || {
                let r = (|| -> anyhow::Result<String> {
                    let e = local::entry_from_url(&url2, identity.as_deref())?;
                    let added = local::add_entry(&name, e, true)?;
                    Ok(if added { format!("Ajouté à « {name} »") } else { format!("Déjà présent dans « {name} »") })
                })();
                let _ = ev_tx2.send_blocking(Event::Local(r.map_err(|e| format!("{e:#}"))));
            });
        }
    });
    pop
}
