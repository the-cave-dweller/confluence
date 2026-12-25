//! What the links on screen look like, for who wants to know.

use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;
use confluence_core::ipc::{Reply, Request, feature};
use confluence_core::model::LinkPreview;

use super::{ChatView, Item};
use crate::previews::{self, Card};
use crate::{bubbles, pictures};

/// How long the list has to rest before its links are looked at: nothing is
/// asked of those that only pass by.
const REST: Duration = Duration::from_millis(250);

impl ChatView {
    /// Whether the user wants to see what links look like.
    pub fn want_previews(&self, wanted: bool) {
        if !self.previews.borrow_mut().want(wanted) {
            return;
        }
        for item in &mut self.state.borrow_mut().items {
            item.stale |= self.previews.borrow().is_known(&item.msg);
        }
        self.draw();
        self.look_at_links();
    }

    /// Something else may be on screen now.
    pub(super) fn look_at_links(&self) {
        if !self.previews.borrow().are_wanted() || !self.client.has(feature::LINK_PREVIEWS) {
            return;
        }
        let turn = self.looks.get() + 1;
        self.looks.set(turn);
        let weak = self.me.clone();
        glib::timeout_add_local_once(REST, move || {
            if let Some(this) = weak.upgrade().filter(|this| this.looks.get() == turn) {
                this.ask_for_links();
            }
        });
    }

    fn is_on_screen(&self, item: &Item) -> bool {
        let Some(bubble) = item.bubble.as_ref().filter(|bubble| bubble.widget.is_mapped()) else { return false };
        let view = self.scroller.vadjustment();
        let place = self.place_in(&bubble.widget);
        place.is_some_and(|at| f64::from(at.y() + at.height()) > view.value() && f64::from(at.y()) < view.value() + view.page_size())
    }

    /// Asks for what is not known of the links on screen.
    fn ask_for_links(&self) {
        let new = {
            let st = self.state.borrow();
            let seen = st.items.iter().filter(|item| previews::link_of(&item.msg).is_some() && self.is_on_screen(item));
            self.previews.borrow_mut().ask(seen.map(|item| &item.msg))
        };
        for link in new {
            let (client, weak) = (self.client.clone(), self.me.clone());
            glib::spawn_future_local(async move {
                let preview = match client.request(Request::LinkPreview { url: link.clone() }).await {
                    Ok(Reply::LinkPreview { preview: Some(preview) }) => preview,
                    Ok(_) => return,
                    Err(e) => return log::info!("[ui] asking what a link looks like: {e:#}"),
                };
                // Read before it is shown, so that the card has its size at
                // once.
                let picture = match &preview.image {
                    Some(file) => pictures::fitted(file, bubbles::LINK_PICTURE_SIDE).await,
                    None => None,
                };
                if let Some(this) = weak.upgrade() {
                    let size = picture.as_ref().map(|picture| (picture.width, picture.height));
                    this.link_is(&link, preview, size);
                }
            });
        }
    }

    fn link_is(&self, link: &str, preview: LinkPreview, picture: Option<(u32, u32)>) {
        if !self.previews.borrow_mut().came(link, Card { preview, picture }) {
            return;
        }
        for item in &mut self.state.borrow_mut().items {
            item.stale |= previews::link_of(&item.msg) == Some(link);
        }
        self.draw();
    }
}
