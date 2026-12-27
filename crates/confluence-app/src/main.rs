//! `confluence`: the libadwaita interface. It holds no connections itself; the
//! `confluenced` service does, so closing the window loses nothing.

mod album;
mod appearance;
mod ask;
mod audio;
mod backdrop;
mod bubbles;
mod call;
mod call_view;
mod cameras;
mod canvas;
mod chat_menu;
mod chat_row;
mod chat_search;
mod chat_view;
mod client;
mod clip;
mod contacts;
mod crossfade;
mod details;
mod emoji;
mod empty_state;
mod explain;
mod fit;
mod forward;
mod i18n;
mod links;
mod login;
mod media_tile;
mod message_menu;
mod motion;
mod mpris;
mod network;
mod new_chat;
mod one_file;
mod official;
mod paging;
mod pictures;
mod player_bar;
mod previews;
mod ring;
mod search;
mod seek_line;
mod send_preview;
mod senders;
mod settings;
mod shared_media;
mod sheet;
mod shortcuts;
mod speaker;
mod stage;
mod sticker_files;
mod sticker_grid;
mod sticker_library;
mod sticker_manager;
mod sticker_mark;
mod sticker_panel;
mod sticker_preview;
mod sticker_shelf;
mod sticker_sync;
mod sticker_view;
mod tab_bar;
mod tabs;
mod tail;
mod toasts;
mod transfers;
mod video;
mod viewer;
mod voice_widget;
mod welcome;
mod window;
mod window_file;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use confluence_core::APP_ID;

use crate::client::Client;
use crate::i18n::tr;
use crate::settings::Page;
use crate::window::MainWindow;

const STYLE: &str = include_str!("style.css");

type Shared = Rc<RefCell<Option<Rc<MainWindow>>>>;

/// Splits `--chat ACCOUNT CHAT` off the command line; the rest goes to GTK.
fn split_args() -> (Option<(String, String)>, Vec<String>) {
    let mut rest = Vec::new();
    let mut chat = None;
    let mut args = std::env::args();
    while let Some(arg) = args.next() {
        if arg == "--chat" {
            if let (Some(account), Some(id)) = (args.next(), args.next()) {
                chat = Some((account, id));
            }
        } else {
            rest.push(arg);
        }
    }
    (chat, rest)
}

fn main() -> glib::ExitCode {
    env_logger::Builder::new()
        .filter_level(log::LevelFilter::Warn)
        .filter_module("confluence", log::LevelFilter::Info)
        .parse_env("CONFLUENCE_LOG")
        .init();
    if let Err(e) = gst::init() {
        log::error!("[main] GStreamer is unavailable, voice messages and calls will not work: {e}");
    }

    let (chat, args) = split_args();
    let app = adw::Application::builder().application_id(APP_ID).build();
    let shared: Shared = Rc::new(RefCell::new(None));

    let holder = shared.clone();
    app.connect_startup(move |app| {
        let provider = gtk::CssProvider::new();
        let corners = appearance::corners(appearance::RADIUS, false);
        provider.load_from_string(&format!("{STYLE}{corners}{}", network::css()));
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }

        // Run from the build tree, the app's own icons are not installed.
        if let (Some(display), Ok(exe)) = (gdk::Display::default(), std::env::current_exe()) {
            let icons = exe.parent().map(|dir| dir.join("../../data/icons")).filter(|dir| dir.is_dir());
            if let Some(icons) = icons {
                gtk::IconTheme::for_display(&display).add_search_path(icons);
            }
        }

        let theme = appearance::Theme::load();

        let client = Client::new();
        let main = MainWindow::new(app, client.clone(), theme);
        let weak = Rc::downgrade(&main);
        client.on_event(move |event| {
            if let Some(main) = weak.upgrade() {
                main.handle(event);
            }
        });
        let weak = Rc::downgrade(&main);
        client.on_link(move |up| {
            if let Some(main) = weak.upgrade() {
                main.link_changed(up);
            }
        });
        client.start();

        let add_account = gio::SimpleAction::new("add-account", None);
        let weak = Rc::downgrade(&main);
        add_account.connect_activate(move |_, _| {
            if let Some(main) = weak.upgrade() {
                main.show_login();
            }
        });
        // The settings: from their index, or at one of their pages.
        let show_settings: Rc<dyn Fn(Option<Page>)> = {
            let weak = Rc::downgrade(&main);
            Rc::new(move |page| {
                if let Some(main) = weak.upgrade() {
                    main.show_settings(page);
                }
            })
        };
        let all_settings = gio::SimpleAction::new("settings", None);
        let look = gio::SimpleAction::new("appearance", None);
        let accounts = gio::SimpleAction::new("accounts", None);
        for (action, page) in [(&all_settings, None), (&look, Some(Page::Appearance)), (&accounts, Some(Page::Accounts))] {
            let show = show_settings.clone();
            action.connect_activate(move |_, _| show(page));
        }
        let settings_page = gio::SimpleAction::new("settings-page", Some(&String::static_variant_type()));
        settings_page.connect_activate(move |_, parameter| {
            let id = parameter.and_then(|p| p.get::<String>()).unwrap_or_default();
            show_settings(Page::by_id(&id));
        });
        let whatsapp = gio::SimpleAction::new("whatsapp", None);
        let weak = Rc::downgrade(&main);
        whatsapp.connect_activate(move |_, _| {
            if let Some(main) = weak.upgrade() { main.show_whatsapp(); }
        });
        let stickers = gio::SimpleAction::new("stickers", None);
        let weak = Rc::downgrade(&main);
        stickers.connect_activate(move |_, _| {
            if let Some(main) = weak.upgrade() {
                main.show_stickers();
            }
        });
        let about = gio::SimpleAction::new("about", None);
        let weak = Rc::downgrade(&main);
        about.connect_activate(move |_, _| {
            let Some(main) = weak.upgrade() else { return };
            let dialog = adw::AboutDialog::new();
            dialog.set_application_name("Confluence");
            dialog.set_application_icon(APP_ID);
            dialog.set_version(env!("CARGO_PKG_VERSION"));
            dialog.set_comments(tr("Messaging for Matrix, WhatsApp and Telegram"));
            dialog.set_copyright("© 2026 the-cave-dweller");
            // A text of our own: setting it switches the license type to "custom".
            dialog.set_license(tr(
                "Reserved Commerce Covenant 1.0\n\nFree of charge for personal, non-commercial use. The author reserves commercial rights: any other use needs written permission.\n\nThe full text is in /usr/share/doc/confluence/LICENSE.",
            ));
            dialog.present(Some(&main.window));
        });
        // Used by the daemon when a notification is clicked.
        let open_chat = gio::SimpleAction::new("open-chat", Some(&<(String, String)>::static_variant_type()));
        let weak = Rc::downgrade(&main);
        open_chat.connect_activate(move |_, parameter| {
            let (Some(main), Some(key)) = (weak.upgrade(), parameter.and_then(|p| p.get::<(String, String)>())) else {
                return;
            };
            main.show_chat(&key);
        });
        let new_chat = gio::SimpleAction::new("new-chat", None);
        let weak = Rc::downgrade(&main);
        new_chat.connect_activate(move |_, _| {
            if let Some(main) = weak.upgrade() {
                main.show_new_chat();
            }
        });
        let shortcuts = gio::SimpleAction::new("shortcuts", None);
        let weak = Rc::downgrade(&main);
        shortcuts.connect_activate(move |_, _| {
            if let Some(main) = weak.upgrade() {
                main.show_shortcuts();
            }
        });
        let quit = gio::SimpleAction::new("quit", None);
        let target = app.clone();
        quit.connect_activate(move |_, _| target.quit());
        for action in [&add_account, &accounts, &whatsapp, &stickers, &all_settings, &look, &settings_page, &about, &open_chat, &new_chat, &shortcuts, &quit] {
            app.add_action(action);
        }
        app.set_accels_for_action("app.quit", &["<Control>q"]);
        app.set_accels_for_action("app.settings", &["<Control>comma"]);
        app.set_accels_for_action("app.new-chat", &["<Control>n"]);
        app.set_accels_for_action("app.shortcuts", &["<Control>question"]);

        *holder.borrow_mut() = Some(main);
    });

    let holder = shared.clone();
    app.connect_activate(move |_| {
        if let Some(main) = holder.borrow().as_ref() {
            main.window.present();
        }
    });

    if let Some(key) = chat {
        // With the app already running, hand the chat to that instance.
        if let Err(e) = app.register(gio::Cancellable::NONE) {
            log::error!("[main] cannot register the application: {e}");
            return glib::ExitCode::FAILURE;
        }
        app.activate_action("open-chat", Some(&key.to_variant()));
        if app.is_remote() {
            return glib::ExitCode::SUCCESS;
        }
    }
    app.run_with_args(&args)
}
