//! Choose a transport before asking for a new account. The selected state is
//! always what the daemon committed, including after a declined delegation.
use super::*;
use confluence_core::ipc::feature;
use confluence_core::model::WhatsappMode;
use serde_json::json;

impl Dialog {
    pub(super) fn routes(&self) -> adw::NavigationPage {
        let body = column();
        body.append(&head(
            "whatsapp",
            tr("WhatsApp"),
            tr("Only one works in Confluence at a time. The others stop here and are hidden, but stay linked."),
        ));
        let choices = column();
        body.append(&choices);
        let page = page(tr("WhatsApp"), "whatsapp", &body);
        let weak = self.me.clone();
        page.connect_showing(move |_| {
            if let Some(this) = weak.upgrade() {
                this.choose(&choices, Request::GetSettings);
            }
        });
        page
    }

    fn choose(&self, rows: &gtk::Box, request: Request) {
        let (weak, rows) = (self.me.clone(), rows.clone());
        rows.set_sensitive(false);
        let waiting = hint(tr("Connecting…"));
        rows.prepend(&waiting);
        glib::spawn_future_local(async move {
            let Some(this) = weak.upgrade() else { return };
            let result = this.client.request(request).await;
            rows.remove(&waiting);
            rows.set_sensitive(true);
            if !this.client.has(feature::WHATSAPP_MODE) {
                rows.append(&hint(tr("Update the Confluence service to choose a connection.")));
                return;
            }
            let settings = match result {
                Ok(Reply::Settings { settings, .. }) => settings,
                Err(e) => {
                    (this.toast)(crate::i18n::tr_dyn(&e.to_string()));
                    return;
                }
                _ => return,
            };
            while let Some(child) = rows.first_child() {
                rows.remove(&child);
            }
            let mode = settings.accounts.whatsapp;
            let options = adw::PreferencesGroup::new();
            for (id, icon, title, help) in [
                (
                    WhatsappMode::Bridge,
                    "whatsapp",
                    tr("WhatsApp Web"),
                    tr("Confluence as a linked device of the WhatsApp on your phone."),
                ),
                (
                    WhatsappMode::Matrix,
                    "matrix",
                    tr("Matrix bridge"),
                    tr("The WhatsApp rooms of your Matrix server or of Beeper."),
                ),
                (
                    WhatsappMode::Arton,
                    "whatsapp",
                    tr("Native WhatsApp"),
                    tr("The Android app itself, inside Confluence through ARTON."),
                ),
            ] {
                let row = adw::ActionRow::new();
                row.set_title(title);
                row.set_subtitle(help);
                row.add_prefix(&network::circle(icon, "small"));
                row.set_activatable(true);
                if id == mode {
                    let check = gtk::Image::from_icon_name("object-select-symbolic");
                    check.add_css_class("success");
                    check.set_tooltip_text(Some(tr("Selected")));
                    row.add_suffix(&check);
                }
                let (weak, target) = (weak.clone(), rows.downgrade());
                row.connect_activated(move |_| {
                    let (Some(this), Some(target)) = (weak.upgrade(), target.upgrade()) else {
                        return;
                    };
                    if id == mode && id != WhatsappMode::Arton {
                        return;
                    }
                    this.choose(
                        &target,
                        Request::SetSettings {
                            changes: json!({"accounts":{"whatsapp":id}}),
                        },
                    );
                });
                options.add(&row);
            }
            rows.append(&options);
            if mode == WhatsappMode::Arton {
                let ways = adw::PreferencesGroup::new();
                ways.set_title(tr("How to use it"));
                for (chats, title, help) in [
                    (true, tr("Chats in Confluence"), tr("Its conversations are here with the others. You write text here; the rest is done in WhatsApp.")),
                    (false, tr("Original interface"), tr("Its conversations stay in WhatsApp. Your sticker packs can be added to it.")),
                ] {
                    let row = adw::ActionRow::new();
                    row.set_title(title);
                    row.set_subtitle(help);
                    row.set_activatable(true);
                    if chats == settings.accounts.whatsapp_chats {
                        let check = gtk::Image::from_icon_name("object-select-symbolic");
                        check.add_css_class("success");
                        check.set_tooltip_text(Some(tr("Selected")));
                        row.add_suffix(&check);
                    }
                    let (weak, target) = (weak.clone(), rows.downgrade());
                    row.connect_activated(move |_| {
                        if let (Some(this), Some(target)) = (weak.upgrade(), target.upgrade()) {
                            let changes = json!({"accounts":{"whatsapp":"arton","whatsapp_chats":chats}});
                            this.choose(&target, Request::SetSettings { changes });
                        }
                    });
                    ways.add(&row);
                }
                rows.append(&ways);
            }
            let next = adw::PreferencesGroup::new();
            rows.append(&next);
            match mode {
                WhatsappMode::Matrix | WhatsappMode::Bridge => {
                    let routes: &[(&'static str, &str)] = if mode == WhatsappMode::Matrix {
                        &[("matrix", tr("Link Matrix")), ("beeper", tr("Link Beeper"))]
                    } else {
                        &[("whatsapp-web", tr("Link a device"))]
                    };
                    for &(tag, title) in routes {
                        let action = adw::ActionRow::new();
                        action.set_title(title);
                        action.set_activatable(true);
                        action.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                        let weak = weak.clone();
                        action.connect_activated(move |_| {
                            if let Some(this) = weak.upgrade() {
                                this.nav.push_by_tag(tag)
                            }
                        });
                        next.add(&action);
                    }
                }
                WhatsappMode::Arton => {
                    let granted = crate::official::status("status").await;
                    let open = pill(
                        if granted.is_some() {
                            tr("Open WhatsApp")
                        } else {
                            tr("Request access in ARTON")
                        },
                        true,
                    );
                    let (weak, target) = (weak.clone(), rows.downgrade());
                    open.connect_clicked(move |button| {
                        if granted.is_some() {
                            crate::official::open(button);
                        } else if let (Some(this), Some(target)) = (weak.upgrade(), target.upgrade()) {
                            this.choose(
                                &target,
                                Request::SetSettings {
                                    changes: json!({"accounts":{"whatsapp":"arton"}}),
                                },
                            );
                        }
                    });
                    rows.insert_child_after(&open, Some(&options));
                    if let Some(hidden) = granted {
                        let hide = adw::SwitchRow::new();
                        hide.set_title(tr("Hide the WhatsApp icon"));
                        hide.set_subtitle(tr(
                            "You can restore it or revoke access in ARTON → Delegated interfaces.",
                        ));
                        hide.set_active(hidden);
                        hide.connect_active_notify(move |row| {
                            if !row.is_sensitive() {
                                return;
                            }
                            let (wanted, row) = (row.is_active(), row.clone());
                            row.set_sensitive(false);
                            glib::spawn_future_local(async move {
                                let actual = crate::official::status(if wanted { "hide" } else { "show" }).await;
                                row.set_active(actual.unwrap_or(!wanted));
                                if actual != Some(wanted) {
                                    row.set_subtitle(tr("Check the permission in ARTON and try again."));
                                }
                                row.set_sensitive(true);
                            });
                        });
                        next.add(&hide);
                    }
                }
                WhatsappMode::None => {}
            }
            let manage = adw::SwitchRow::new();
            manage.set_title(tr("Manage local Matrix bridge"));
            manage.set_subtitle(tr(
                "Start mautrix-whatsapp.service only for Matrix. Remote bridges keep running.",
            ));
            manage.set_active(settings.accounts.whatsapp_service);
            let target = rows.downgrade();
            let me = weak.clone();
            manage.connect_active_notify(move |s| {
                let (Some(this), Some(target)) = (me.upgrade(), target.upgrade()) else {
                    return;
                };
                if !target.is_sensitive() {
                    return;
                }
                let requested = s.is_active();
                // The previous setting stays in force until the service replies.
                target.set_sensitive(false);
                s.set_active(!requested);
                this.choose(
                    &target,
                    Request::SetSettings {
                        changes: json!({"accounts":{"whatsapp_service":requested}}),
                    },
                );
            });
            next.add(&manage);
            if mode != WhatsappMode::None {
                let stop = pill(tr("Pause WhatsApp"), false);
                let target = rows.downgrade();
                stop.connect_clicked(move |_| {
                    if let (Some(this), Some(target)) = (weak.upgrade(), target.upgrade()) {
                        this.choose(
                            &target,
                            Request::SetSettings {
                                changes: json!({"accounts":{"whatsapp":"none"}}),
                            },
                        );
                    }
                });
                rows.append(&stop);
            }
            this.fit_height();
        });
    }
}
