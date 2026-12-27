//! One sticker seen large in the middle of the window, animated if it is, with
//! what can be done with it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use confluence_core::ipc::Request;
use confluence_core::model::{Account, Protocol, Sticker};
use gtk::{gdk, glib};

use crate::ask::{self, Question};
use crate::client::Client;
use crate::explain::explain;
use crate::i18n::{tr, trn};
use crate::sticker_shelf::reachable;
use crate::toasts::{self, Toast};
use crate::{motion, network, pictures, sheet, stage};

/// Side of the sticker, and the width of all of it.
const SIDE: i32 = 220;
const WIDTH: i32 = 300;

/// What a preview needs to know beside the sticker.
pub struct About<'a> {
    pub client: &'a Client,
    /// Tells what ends after it was closed.
    pub toast: &'a Toast,
    pub accounts: &'a [Account],
    /// The small version, for until the full one is there.
    pub small: Option<gdk::Texture>,
    /// Sends it, where there is a conversation to send it to.
    pub send: Option<Box<dyn Fn()>>,
    /// Sharing leaves recipient selection and confirmation to the official app.
    pub official: bool,
}

struct Preview {
    dialog: adw::Dialog,
    client: Client,
    toast: Toast,
    accounts: Vec<Account>,
    sticker: Rc<Sticker>,
    favorite: gtk::Button,
    is_favorite: Cell<bool>,
    save: gtk::Box,
    /// Those that hold it.
    networks: RefCell<Vec<Protocol>>,
    me: Weak<Preview>,
}

/// A round button with its name under it.
fn round(icon: &str, caption: &str) -> (gtk::Box, gtk::Button) {
    let button = gtk::Button::from_icon_name(icon);
    button.set_halign(gtk::Align::Center);
    for class in ["circular", "preview-act"] {
        button.add_css_class(class);
    }
    let label = gtk::Label::new(Some(caption));
    label.add_css_class("caption");
    button.update_property(&[gtk::accessible::Property::Label(caption)]);
    let column = gtk::Box::new(gtk::Orientation::Vertical, 4);
    column.append(&button);
    column.append(&label);
    (column, button)
}

pub fn open(parent: &impl IsA<gtk::Widget>, sticker: &Rc<Sticker>, about: About) {
    let picture = gtk::Picture::new();
    picture.set_can_shrink(true);
    // A picture asks for the size of its image; laid over a box of a fixed
    // size it takes that size instead.
    let area = gtk::Box::new(gtk::Orientation::Vertical, 0);
    area.set_size_request(SIDE, SIDE);
    let frame = gtk::Overlay::new();
    frame.set_child(Some(&area));
    frame.add_overlay(&picture);
    frame.set_halign(gtk::Align::Center);
    picture.set_paintable(about.small.as_ref());
    let (shown, path) = (picture.downgrade(), sticker.path.clone());
    glib::idle_add_local_once(move || {
        let Some(shown) = shown.upgrade() else { return };
        if let Some(texture) = pictures::load(&path) {
            shown.set_paintable(Some(&texture));
        }
        stage::animate(&shown, &path, stage::Role::Opened);
    });

    // What it stands for and where it comes from.
    let words = sticker.keywords.iter().take(6).chain(&sticker.pack);
    let line = gtk::Label::new(Some(&words.map(String::as_str).collect::<Vec<_>>().join("  ")));
    line.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.set_visible(!line.text().is_empty());
    line.set_tooltip_text(sticker.pack.as_deref());
    line.add_css_class("dim-label");

    let send = gtk::Button::with_label(tr("Send"));
    for class in ["suggested-action", "pill"] {
        send.add_css_class(class);
    }
    send.set_visible(about.send.is_some());
    let (favorite_column, favorite) = round("non-starred-symbolic", tr("Favourite"));
    let (save, save_button) = round("list-add-symbolic", tr("Save in…"));
    let (delete_column, delete) = round("user-trash-symbolic", tr("Delete"));
    delete.add_css_class("error");
    let acts = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    acts.set_homogeneous(true);
    for column in [&favorite_column, &save, &delete_column] {
        acts.append(column);
    }

    let column = gtk::Box::new(gtk::Orientation::Vertical, 12);
    column.add_css_class("sticker-preview");
    for part in [frame.upcast_ref::<gtk::Widget>(), line.upcast_ref(), send.upcast_ref(), acts.upcast_ref()] {
        column.append(part);
    }
    let path = std::path::PathBuf::from(&sticker.path);
    if about.official && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("webp")) && path.is_file() {
        let share = gtk::Button::with_label(tr("Share on WhatsApp · ARTON"));
        share.add_css_class("pill");
        share.connect_clicked(move |button| crate::official::share(button, &path));
        column.append(&share);
    }
    let header = adw::HeaderBar::new();
    header.set_show_title(false);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&column));
    let overlay = adw::ToastOverlay::new();
    overlay.set_child(Some(&view));
    let dialog = adw::Dialog::new();
    dialog.set_title(tr("Sticker"));
    dialog.set_presentation_mode(adw::DialogPresentationMode::Floating);
    dialog.set_content_width(WIDTH);
    dialog.set_child(Some(&overlay));

    let this = Rc::new_cyclic(|me| Preview {
        dialog,
        client: about.client.clone(),
        toast: toasts::over(&overlay, toasts::BRIEF, about.toast.clone()),
        accounts: about.accounts.to_vec(),
        sticker: sticker.clone(),
        favorite,
        is_favorite: Cell::new(sticker.favorite),
        save,
        networks: RefCell::new(sticker.networks.clone()),
        me: me.clone(),
    });
    this.look();
    // Alone the dialog keeps what it needs, until it is gone.
    let kept = RefCell::new(Some(this.clone()));
    this.dialog.connect_closed(move |_| drop(kept.take()));
    // Never on what deletes it.
    this.dialog.set_focus(Some(if about.send.is_some() { &send } else { &this.favorite }));
    if let Some(sends) = about.send {
        let weak = this.me.clone();
        send.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.dialog.close();
            }
            sends();
        });
        this.dialog.set_default_widget(Some(&send));
    }
    let weak = this.me.clone();
    this.favorite.connect_clicked(move |_| {
        if let Some(this) = weak.upgrade() {
            this.turn_favorite();
        }
    });
    let weak = this.me.clone();
    save_button.connect_clicked(move |button| {
        if let Some(this) = weak.upgrade() {
            this.save_in(button);
        }
    });
    let weak = this.me.clone();
    delete.connect_clicked(move |_| {
        if let Some(this) = weak.upgrade() {
            this.delete();
        }
    });
    this.dialog.present(Some(parent));
    motion::grow(&frame);
}

impl Preview {
    /// Shows whether it is a favourite and whether it can go somewhere else.
    fn look(&self) {
        let is_favorite = self.is_favorite.get();
        motion::swap_icon(&self.favorite, if is_favorite { "starred-symbolic" } else { "non-starred-symbolic" });
        self.favorite.set_tooltip_text(Some(if is_favorite { tr("Remove from favourites") } else { tr("Add to favourites") }));
        if is_favorite { self.favorite.add_css_class("on") } else { self.favorite.remove_css_class("on") }
        self.save.set_visible(!self.others().is_empty());
    }

    /// The linked networks that do not hold it yet.
    fn others(&self) -> Vec<Protocol> {
        let networks = self.networks.borrow();
        network::for_stickers(&self.accounts).into_iter().filter(|network| !networks.contains(network)).collect()
    }

    /// Asks for something, and runs `then` once it is done.
    fn request(&self, request: Request, then: impl FnOnce(&Preview) + 'static) {
        let (client, toast, weak) = (self.client.clone(), self.toast.clone(), self.me.clone());
        glib::spawn_future_local(async move {
            match client.request(request).await {
                Ok(_) => {
                    if let Some(this) = weak.upgrade() {
                        then(&this);
                    }
                }
                Err(e) => toast(explain(&e, "Could not change the stickers")),
            }
        });
    }

    fn turn_favorite(&self) {
        let favorite = !self.is_favorite.get();
        self.request(Request::SetStickerFavorite { sticker: self.sticker.id.clone(), favorite }, move |this| {
            this.is_favorite.set(favorite);
            this.look();
        });
    }

    fn save_in(&self, button: &gtk::Button) {
        let others = self.others();
        let choices: Vec<_> = others.iter().map(|&n| (network::icon(n), network::name_for(n, &self.accounts).to_string(), false)).collect();
        let weak = self.me.clone();
        sheet::choose(button, &choices, move |at| {
            let Some(this) = weak.upgrade() else { return };
            let network = others[at];
            if !reachable(&this.accounts, network) {
                return (this.toast)(tr("No account of that network is connected").to_string());
            }
            this.request(Request::FileSticker { sticker: this.sticker.id.clone(), network, favorite: true }, move |this| {
                this.networks.borrow_mut().push(network);
                this.look();
                (this.toast)(tr("Sticker saved").to_string());
            });
        });
    }

    fn delete(&self) {
        let body = trn(
            "{} sticker will be deleted from the library and from the networks where it can be removed.",
            "{} stickers will be deleted from the library and from the networks where they can be removed.",
            1,
        );
        let question = Question { title: tr("Delete the sticker?").to_string(), body, tick: None, accept: tr("Delete") };
        let weak = self.me.clone();
        ask::ask(&self.dialog, question, move |_| {
            if let Some(this) = weak.upgrade() {
                this.request(Request::RemoveSticker { sticker: this.sticker.id.clone() }, |this| {
                    this.dialog.close();
                });
            }
        });
    }
}
