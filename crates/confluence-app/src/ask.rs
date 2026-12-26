//! Questions before something is lost. Each is one function without widgets,
//! and one helper shows them all.

use std::cell::Cell;

use adw::prelude::*;
use confluence_core::model::*;
use confluence_core::rights::allows;

use crate::chat_menu::Entry;
use crate::i18n::{tr, trf};

/// Something that goes along with an act when it is ticked.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tick {
    pub label: String,
    /// What the question says instead while it is on.
    pub body: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Question {
    pub title: String,
    pub body: String,
    pub tick: Option<Tick>,
    /// The answer that does it.
    pub accept: &'static str,
}

/// The question about something to do with a chat, for what loses anything.
/// `network` is the name of its network.
pub fn about(entry: Entry, account: &Account, chat: &Chat, network: &str) -> Option<Question> {
    let name = chat.name.as_str();
    let also = |body| Tick { label: trf("Also for {}", name), body };
    let leaving = |what: &'static str| format!("{} {}", tr("You will leave the group."), tr(what));
    let plain = |title, body, accept| Question { title, body, tick: None, accept };
    Some(match entry {
        Entry::Clear => Question {
            tick: allows(account, chat, cap::CHAT_CLEAR_ALL).then(|| also(None)),
            ..plain(
                tr("Clear this chat?").to_string(),
                trf("The messages are removed from {} on all your devices.", network),
                tr("Clear"),
            )
        },
        Entry::ClearHere => plain(
            tr("Clear this chat?").to_string(),
            trf("The messages are removed from this device only. {} keeps them.", network),
            tr("Clear"),
        ),
        Entry::Block => plain(
            trf("Block {}?", name),
            trf("They will not be able to call you or write to you on {}.", network),
            tr("Block"),
        ),
        Entry::Leave => plain(trf("Leave {}?", name), leaving("It stays in your list."), tr("Leave")),
        Entry::DeleteAndLeave => plain(
            trf("Delete and leave {}?", name),
            leaving("It will be removed from your list on all your devices."),
            tr("Delete and leave"),
        ),
        Entry::Delete => {
            let both = "It leaves your chat list on {} too. The other side keeps their copy.";
            let everyone = chat.kind == ChatKind::Direct && allows(account, chat, cap::CHAT_DELETE_ALL);
            // Its second sentence is no longer true then.
            let first = tr(both).split_inclusive(". ").next().unwrap_or_default().replacen("{}", network, 1);
            let tick = everyone.then(|| also(Some(first + &trf("It is deleted for {} too.", name))));
            let body = trf(both, network);
            Question { tick, ..plain(tr("Delete this chat?").to_string(), body, tr("Delete")) }
        }
        Entry::DeleteForEveryone => plain(
            trf("Delete {} for everyone?", name),
            leaving("The group and its messages are deleted for every member. This cannot be undone."),
            tr("Delete for everyone"),
        ),
        Entry::Read
        | Entry::Unread
        | Entry::Pin
        | Entry::Unpin
        | Entry::Mute
        | Entry::Unmute
        | Entry::Archive
        | Entry::Unarchive
        | Entry::Unblock => return None,
    })
}

/// Asks over `parent`. `accepted` is told of a yes, and whether the tick was
/// on. Anything else than that answer leaves things as they are.
pub fn ask(parent: &impl IsA<gtk::Widget>, question: Question, accepted: impl Fn(bool) + 'static) {
    let dialog = adw::AlertDialog::new(Some(&question.title), Some(&question.body));
    // Names of people and chats are no markup.
    dialog.set_heading_use_markup(false);
    dialog.set_body_use_markup(false);
    dialog.add_response("cancel", tr("Cancel"));
    dialog.add_response("accept", question.accept);
    dialog.set_response_appearance("accept", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let tick = question.tick.map(|tick| {
        let text = gtk::Label::new(Some(&tick.label));
        text.set_wrap(true);
        text.set_xalign(0.0);
        let check = gtk::CheckButton::new();
        check.set_child(Some(&text));
        check.add_css_class("question-tick");
        check.set_halign(gtk::Align::Center);
        if let Some(ticked) = tick.body {
            let (plain, of) = (question.body, dialog.downgrade());
            check.connect_toggled(move |check| {
                if let Some(dialog) = of.upgrade() {
                    dialog.set_body(if check.is_active() { &ticked } else { &plain });
                }
            });
        }
        dialog.set_extra_child(Some(&check));
        check
    });
    let told = Cell::new(false);
    dialog.connect_response(None, move |_, response| {
        if response == "accept" && !told.replace(true) {
            accepted(tick.as_ref().is_some_and(|tick| tick.is_active()));
        }
    });
    present(&dialog, parent);
}

/// Shows a question with the focus on the answer that loses nothing, which is
/// the default one: the last one would have it otherwise, and with it the
/// Return key.
pub fn present(question: &adw::AlertDialog, parent: &impl IsA<gtk::Widget>) {
    // Once before it is shown, for when something else closes at the same
    // moment, and once more when it knows whether its answers are in a row.
    question.set_focus(question.default_widget().as_ref());
    question.present(Some(parent));
    if let Some(answer) = question.default_widget() {
        answer.grab_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::account;

    fn chat(name: &str, kind: ChatKind, caps: &[&str]) -> Chat {
        Chat { name: name.into(), kind, caps: Some(caps.iter().map(|c| c.to_string()).collect()), ..Chat::default() }
    }

    fn of(entry: Entry, chat: &Chat) -> Question {
        about(entry, &account("a", Protocol::Whatsapp), chat, "WhatsApp").unwrap()
    }

    #[test]
    fn each_act_that_loses_something_is_asked_about() {
        let ana = chat("Ana", ChatKind::Direct, &[]);
        let club = chat("Club", ChatKind::Group, &[]);
        for (entry, chat, title, body, accept) in [
            (
                Entry::Clear,
                &ana,
                tr("Clear this chat?").to_string(),
                trf("The messages are removed from {} on all your devices.", "WhatsApp"),
                tr("Clear"),
            ),
            (
                Entry::ClearHere,
                &ana,
                tr("Clear this chat?").to_string(),
                trf("The messages are removed from this device only. {} keeps them.", "WhatsApp"),
                tr("Clear"),
            ),
            (
                Entry::Block,
                &ana,
                trf("Block {}?", "Ana"),
                trf("They will not be able to call you or write to you on {}.", "WhatsApp"),
                tr("Block"),
            ),
            (
                Entry::Delete,
                &ana,
                tr("Delete this chat?").to_string(),
                trf("It leaves your chat list on {} too. The other side keeps their copy.", "WhatsApp"),
                tr("Delete"),
            ),
            (
                Entry::Leave,
                &club,
                trf("Leave {}?", "Club"),
                format!("{} {}", tr("You will leave the group."), tr("It stays in your list.")),
                tr("Leave"),
            ),
            (
                Entry::DeleteAndLeave,
                &club,
                trf("Delete and leave {}?", "Club"),
                format!("{} {}", tr("You will leave the group."), tr("It will be removed from your list on all your devices.")),
                tr("Delete and leave"),
            ),
            (
                Entry::DeleteForEveryone,
                &club,
                trf("Delete {} for everyone?", "Club"),
                format!(
                    "{} {}",
                    tr("You will leave the group."),
                    tr("The group and its messages are deleted for every member. This cannot be undone.")
                ),
                tr("Delete for everyone"),
            ),
        ] {
            assert_eq!(of(entry, chat), Question { title, body, tick: None, accept }, "{entry:?}");
        }
    }

    #[test]
    fn leaving_or_deleting_a_group_always_says_so() {
        let club = chat("Club", ChatKind::Group, &[]);
        for entry in [Entry::Leave, Entry::DeleteAndLeave, Entry::DeleteForEveryone] {
            assert!(of(entry, &club).body.starts_with(tr("You will leave the group.")), "{entry:?}");
        }
    }

    #[test]
    fn the_other_side_is_offered_only_where_the_chat_allows_it() {
        let ana = chat("Ana", ChatKind::Direct, &[cap::CHAT_CLEAR_ALL, cap::CHAT_DELETE_ALL]);
        let also = trf("Also for {}", "Ana");
        assert_eq!(of(Entry::Clear, &ana).tick, Some(Tick { label: also.clone(), body: None }));
        // What is only emptied here stays there.
        assert_eq!(of(Entry::ClearHere, &ana).tick, None);
        let question = of(Entry::Delete, &ana);
        let tick = question.tick.unwrap();
        assert_eq!(tick.label, also);
        // The first sentence stays, and the other one would not be true.
        let ticked = tick.body.unwrap();
        let first = question.body.split_once(". ").unwrap().0;
        assert_eq!(ticked, format!("{first}. {}", trf("It is deleted for {} too.", "Ana")));

        for (gone, entry) in [(cap::CHAT_CLEAR_ALL, Entry::Clear), (cap::CHAT_DELETE_ALL, Entry::Delete)] {
            let caps: Vec<&str> = [cap::CHAT_CLEAR_ALL, cap::CHAT_DELETE_ALL].into_iter().filter(|cap| *cap != gone).collect();
            assert_eq!(of(entry, &chat("Ana", ChatKind::Direct, &caps)).tick, None);
        }
        // A group is deleted for everyone by an entry of its own.
        assert_eq!(of(Entry::Delete, &chat("Club", ChatKind::Group, &[cap::CHAT_DELETE_ALL])).tick, None);
    }

    #[test]
    fn what_can_be_taken_back_is_done_at_once() {
        let ana = chat("Ana", ChatKind::Direct, &[]);
        use Entry::*;
        for entry in [Read, Unread, Pin, Unpin, Mute, Unmute, Archive, Unarchive, Unblock] {
            assert_eq!(about(entry, &account("a", Protocol::Whatsapp), &ana, "WhatsApp"), None, "{entry:?}");
        }
    }
}
