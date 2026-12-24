//! The Settings dialog.

use std::rc::Rc;

use adw::prelude::*;
use confluence_core::ipc::Event;

use crate::appearance::Theme;
use crate::client::Client;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Appearance,
    Media,
    Storage,
    Privacy,
}

/// Opens the dialog on `page`, over `parent`.
pub fn show(parent: &impl IsA<gtk::Widget>, _client: &Client, theme: &Rc<Theme>, _page: Page) {
    theme.show_dialog(parent);
}

/// Called by the window for every event of the service.
pub fn on_event(_event: &Event) {}
