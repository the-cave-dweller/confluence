//! What waits in the entry of the chats that were left, kept in a file as
//! well: neither another chat nor the end of the program loses it. Nothing here
//! knows of widgets.

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use confluence_core::model::{Content, Message, OutgoingMedia};
use serde_json::{Value, json};

use super::unsent_first;
use crate::bubbles;
use crate::i18n::tr;

/// An account and one of its chats.
pub type Key = (String, String);

/// How long nothing has changed before what is being written goes in the file.
pub const QUIET: Duration = Duration::from_secs(1);

/// How long to wait still, at `now`, for what changed last at `last`. None when
/// it is time to write it.
pub fn rest(last: Instant, now: Instant) -> Option<Duration> {
    QUIET.checked_sub(now.saturating_duration_since(last)).filter(|left| !left.is_zero())
}

/// Whether the file of a recording is still there.
pub fn is_there(recording: &OutgoingMedia) -> bool {
    Path::new(&recording.path).is_file()
}

/// A recording that nobody will send: nothing else has its file.
pub fn throw_away(recording: &OutgoingMedia) {
    let _ = std::fs::remove_file(&recording.path);
}

/// What waits in the entry of a chat that was left.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Draft {
    pub text: String,
    /// The message that it answers.
    pub reply: Option<Message>,
    /// A message that was being changed, and the text it had by then.
    pub edit: Option<(Message, String)>,
    /// A voice message that was recorded.
    pub recording: Option<OutgoingMedia>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.reply.is_none() && self.edit.is_none() && self.recording.is_none()
    }

    /// What the list of chats shows of it. A change to a message that was sent
    /// is no message to be.
    pub fn line(&self) -> Option<String> {
        let text = Some(bubbles::one_line(&self.text)).filter(|line| !line.is_empty());
        text.or_else(|| self.recording.as_ref().map(|_| tr("Voice message").to_string()))
    }

    /// Takes in what waited in another chat that is this one now: that text
    /// comes first. There is room for one recording.
    pub fn join(&mut self, other: Draft) {
        self.text = unsent_first(&other.text, &self.text);
        self.reply = self.reply.take().or(other.reply);
        self.edit = self.edit.take().or(other.edit);
        match other.recording {
            Some(second) if self.recording.is_some() => throw_away(&second),
            Some(only) => self.recording = Some(only),
            None => {}
        }
    }

    fn is_of(&mut self, chat: &str) {
        let about = self.reply.iter_mut().chain(self.edit.iter_mut().map(|(m, _)| m));
        about.for_each(|m| m.chat = chat.to_string());
    }

    /// The message with this id is gone: nothing answers it any more, and what
    /// was made of its text is a text like any other.
    fn leave(&mut self, id: &str) {
        self.reply = self.reply.take().filter(|m| m.id != id);
        if let Some((_, text)) = self.edit.take_if(|(m, _)| m.id == id) {
            self.text = unsent_first(&text, &self.text);
        }
    }

    fn stored(&self, key: &Key) -> Value {
        let mut entry = json!({ "account": key.0, "chat": key.1, "text": self.text });
        if let Some(reply) = &self.reply {
            entry["reply"] = json!(reply);
        }
        if let Some((message, text)) = &self.edit {
            entry["edit"] = json!({ "message": message, "text": text });
        }
        if let Some(recording) = &self.recording {
            entry["recording"] = json!(recording);
        }
        entry
    }

    /// A message that this version cannot read costs that part and not the
    /// text, and so does a recording whose file is gone.
    fn of(entry: &Value) -> Option<(Key, Draft)> {
        let word = |name: &str| entry.get(name).and_then(Value::as_str).map(str::to_string);
        let message = |value: Option<&Value>| serde_json::from_value::<Message>(value?.clone()).ok();
        let key = (word("account")?, word("chat")?);
        let recording = entry.get("recording").and_then(|value| serde_json::from_value(value.clone()).ok()).filter(is_there);
        let mut draft =
            Draft { text: word("text").unwrap_or_default(), reply: message(entry.get("reply")), edit: None, recording };
        if let Some(edit) = entry.get("edit") {
            let text = edit.get("text").and_then(Value::as_str).unwrap_or_default();
            match message(edit.get("message")) {
                Some(m) => draft.edit = Some((m, text.to_string())),
                None => draft.text = unsent_first(text, &draft.text),
            }
        }
        Some((key, draft)).filter(|(_, draft)| !draft.is_empty())
    }
}

#[derive(Default)]
pub struct Drafts {
    /// Where they are kept. None keeps them for this run alone.
    file: Option<PathBuf>,
    kept: HashMap<Key, Draft>,
    /// What the file has.
    written: String,
}

impl Drafts {
    /// Those of an earlier run. A file that cannot be read counts as none.
    pub fn read(file: PathBuf) -> Drafts {
        let written = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("[ui] reading the drafts: {e}");
                }
                String::new()
            }
        };
        let entries: Vec<Value> = match written.is_empty() {
            true => Vec::new(),
            false => serde_json::from_str(&written).unwrap_or_else(|e| {
                log::warn!("[ui] the file with the drafts is not readable: {e}");
                Vec::new()
            }),
        };
        Drafts { file: Some(file), kept: entries.iter().filter_map(Draft::of).collect(), written }
    }

    pub fn get(&self, key: &Key) -> Option<&Draft> {
        self.kept.get(key)
    }

    pub fn take(&mut self, key: &Key) -> Option<Draft> {
        self.kept.remove(key)
    }

    /// The chat is gone, with all that waits there.
    pub fn discard(&mut self, key: &Key) {
        if let Some(recording) = self.take(key).and_then(|draft| draft.recording) {
            throw_away(&recording);
        }
    }

    /// Keeps what waits in a chat now, which may be nothing.
    pub fn put(&mut self, key: Key, draft: Draft) {
        if draft.is_empty() {
            self.kept.remove(&key);
        } else {
            self.kept.insert(key, draft);
        }
    }

    /// A text that did not leave goes before what waits there.
    pub fn put_back(&mut self, key: Key, text: &str) {
        let draft = self.kept.entry(key).or_default();
        draft.text = unsent_first(text, &draft.text);
    }

    /// A recording that did not leave waits there, unless another one does.
    /// Returns whether it does.
    pub fn put_recording(&mut self, key: Key, recording: OutgoingMedia) -> bool {
        let draft = self.kept.entry(key).or_default();
        let kept = draft.recording.is_none();
        draft.join(Draft { recording: Some(recording), ..Default::default() });
        kept
    }

    /// The chat `old` is `new` from now on.
    pub fn renamed(&mut self, old: &Key, new: &Key) {
        if let Some(left) = self.kept.remove(old) {
            self.kept.entry(new.clone()).or_default().join(left);
        }
        if let Some(draft) = self.kept.get_mut(new) {
            draft.is_of(&new.1);
        }
    }

    /// Takes in what became of the messages that some draft is about.
    pub fn messages(&mut self, account: &str, chat: &str, messages: &[Message]) {
        if self.kept.is_empty() {
            return;
        }
        let key = (account.to_string(), chat.to_string());
        for m in messages.iter().filter(|m| matches!(m.content, Content::Deleted)) {
            self.leave(&key, &m.id);
        }
    }

    /// A message of a chat is gone.
    pub fn leave(&mut self, key: &Key, id: &str) {
        if let Some(mut draft) = self.kept.remove(key) {
            draft.leave(id);
            self.put(key.clone(), draft);
        }
    }

    /// Has a text that waits answer a message again.
    pub fn answer(&mut self, key: &Key, replied: Option<Message>) {
        if let Some(draft) = self.kept.get_mut(key).filter(|draft| draft.reply.is_none() && draft.edit.is_none()) {
            draft.reply = replied;
        }
    }

    /// No message of a chat is there any more.
    pub fn emptied(&mut self, key: &Key) {
        if let Some(mut draft) = self.kept.remove(key) {
            let about: Vec<String> = draft.reply.iter().chain(draft.edit.iter().map(|(m, _)| m)).map(|m| m.id.clone()).collect();
            about.iter().for_each(|id| draft.leave(id));
            self.put(key.clone(), draft);
        }
    }

    /// Drops those of the chats that are not there any more.
    pub fn keep_only(&mut self, there: impl Fn(&Key) -> bool) {
        let gone: Vec<Key> = self.kept.keys().filter(|key| !there(key)).cloned().collect();
        gone.iter().for_each(|key| self.discard(key));
    }

    #[cfg(test)]
    pub fn keys(&self) -> Vec<Key> {
        self.kept.keys().cloned().collect()
    }

    /// Puts them in the file, with what is in the entry of the chat that is
    /// `open`. The one before stays whole until this one is.
    pub fn write(&mut self, open: Option<(Key, Draft)>) {
        let Some(file) = self.file.clone() else { return };
        let mut all: Vec<(&Key, &Draft)> = self.kept.iter().collect();
        if let Some((key, draft)) = open.as_ref().filter(|(_, draft)| !draft.is_empty()) {
            all.retain(|(kept, _)| *kept != key);
            all.push((key, draft));
        }
        all.sort_by_key(|(key, _)| *key);
        let entries: Vec<Value> = all.into_iter().map(|(key, draft)| draft.stored(key)).collect();
        let text = if entries.is_empty() { String::new() } else { Value::from(entries).to_string() };
        if text == self.written {
            return;
        }
        match replace(&file, &text) {
            Ok(()) => self.written = text,
            Err(e) => log::warn!("[ui] keeping the drafts: {e}"),
        }
    }
}

/// Gives a file another content, or takes it away when there is none.
fn replace(file: &Path, text: &str) -> std::io::Result<()> {
    if text.is_empty() {
        return std::fs::remove_file(file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = file.with_extension("json.new");
    let _ = std::fs::remove_file(&part);
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    out.write_all(text.as_bytes())?;
    drop(out);
    std::fs::rename(&part, file)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn key(chat: &str) -> Key {
        ("a".to_string(), chat.to_string())
    }

    fn message(chat: &str, id: &str) -> Message {
        let content = Content::Text { body: format!("text of {id}") };
        Message { account: "a".into(), chat: chat.into(), id: id.into(), ts: 5, content, ..Default::default() }
    }

    fn text(text: &str) -> Draft {
        Draft { text: text.into(), ..Default::default() }
    }

    /// A file of this test, which is not there yet.
    fn file(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("confluence-drafts-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder.join("confluence/drafts-gtk.json")
    }

    fn done(file: &Path) {
        let _ = std::fs::remove_dir_all(file.parent().and_then(Path::parent).unwrap());
    }

    #[test]
    fn a_draft_is_there_again_with_what_it_answers() {
        let file = file("kept");
        let mut drafts = Drafts::read(file.clone());
        assert!(drafts.keys().is_empty());
        drafts.put(key("ana"), Draft { reply: Some(message("ana", "m1")), ..text("see you\nat 8") });
        drafts.put(key("luis"), Draft { edit: Some((message("luis", "m2"), "changed".into())), ..text("later") });
        drafts.put(key("marta"), text("  \n"));
        // What is in the entry now goes in the file with the others.
        drafts.write(Some((key("noor"), text("half a"))));

        let mut again = Drafts::read(file.clone());
        let mut keys = again.keys();
        keys.sort();
        assert_eq!(keys, [key("ana"), key("luis"), key("noor")]);
        assert_eq!(again.get(&key("ana")).and_then(Draft::line).as_deref(), Some("see you at 8"));
        let ana = again.take(&key("ana")).unwrap();
        assert_eq!((ana.text.as_str(), ana.reply), ("see you\nat 8", Some(message("ana", "m1"))));
        assert_eq!(again.take(&key("luis")).unwrap().edit, Some((message("luis", "m2"), "changed".to_string())));
        assert!(again.get(&key("ana")).is_none());

        // Only the user reads it, and nothing is left beside it.
        let folder = file.parent().unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
        // Without any there is no file.
        again.put(key("noor"), Draft::default());
        again.write(None);
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
        done(&file);
    }

    #[test]
    fn a_message_that_is_gone_leaves_the_text() {
        let mut drafts = Drafts::default();
        let edit = Some((message("ana", "m2"), "changed".to_string()));
        drafts.put(key("ana"), Draft { reply: Some(message("ana", "m1")), edit, ..text("see you") });
        drafts.put(key("luis"), Draft { reply: Some(message("luis", "m1")), ..Default::default() });
        // Changed is not gone, and the same id in another chat is another one.
        drafts.messages("a", "ana", &[message("ana", "m1")]);
        drafts.messages("a", "marta", &[Message { content: Content::Deleted, ..message("marta", "m1") }]);
        assert!(drafts.get(&key("ana")).unwrap().reply.is_some());

        drafts.messages("a", "ana", &[Message { content: Content::Deleted, ..message("ana", "m1") }]);
        let ana = drafts.get(&key("ana")).unwrap();
        assert!(ana.reply.is_none() && ana.edit.is_some());
        drafts.leave(&key("ana"), "m2");
        assert_eq!(drafts.get(&key("ana")), Some(&text("changed\nsee you")));
        let edit = Some((message("marta", "m2"), "changed".to_string()));
        drafts.put(key("marta"), Draft { reply: Some(message("marta", "m1")), edit, ..text("later") });
        drafts.emptied(&key("marta"));
        assert_eq!(drafts.take(&key("marta")), Some(text("changed\nlater")));
        // One with nothing else in it goes.
        drafts.leave(&key("luis"), "m1");
        assert_eq!(drafts.keys(), [key("ana")]);
    }

    #[test]
    fn a_draft_goes_with_its_chat_and_stays_with_one_that_is_renamed() {
        let mut drafts = Drafts::default();
        for chat in ["ana", "luis", "marta"] {
            drafts.put(key(chat), Draft { reply: Some(message(chat, "m1")), ..text(chat) });
        }
        drafts.keep_only(|key| key.1 != "marta");
        drafts.renamed(&key("luis"), &key("luis-2"));
        let luis = drafts.get(&key("luis-2")).unwrap();
        assert_eq!((luis.text.as_str(), luis.reply.as_ref().map(|m| m.chat.as_str())), ("luis", Some("luis-2")));
        // Of two that are one now, both texts and the answer of the one that
        // keeps its id.
        drafts.renamed(&key("luis-2"), &key("ana"));
        assert_eq!(drafts.keys(), [key("ana")]);
        let ana = drafts.get(&key("ana")).unwrap();
        assert_eq!((ana.text.as_str(), ana.reply.as_ref().map(|m| m.chat.as_str())), ("luis\nana", Some("ana")));
        drafts.renamed(&key("nobody"), &key("ana"));
        assert_eq!(drafts.keys(), [key("ana")]);
        drafts.put_back(key("ana"), "unsent");
        assert_eq!(drafts.get(&key("ana")).unwrap().text, "unsent\nluis\nana");
    }

    #[test]
    fn a_recording_waits_with_its_chat_and_goes_with_it() {
        let file = file("recorded");
        let folder = file.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&folder).unwrap();
        let recorded = |name: &str| {
            let path = folder.join(name);
            std::fs::write(&path, "sound").unwrap();
            OutgoingMedia { path: path.to_string_lossy().into_owned(), duration_ms: Some(4200), ..Default::default() }
        };
        let (one, two, three) = (recorded("one.ogg"), recorded("two.ogg"), recorded("three.ogg"));
        let with = |recording: &OutgoingMedia, words: &str| Draft { recording: Some(recording.clone()), ..text(words) };
        let mut drafts = Drafts::read(file.clone());
        drafts.put(key("ana"), with(&one, ""));
        drafts.put(key("luis"), with(&two, "and this"));
        // The list says that it is there, unless there are words to show.
        assert_eq!(drafts.get(&key("ana")).and_then(Draft::line).as_deref(), Some(tr("Voice message")));
        assert_eq!(drafts.get(&key("luis")).and_then(Draft::line).as_deref(), Some("and this"));
        drafts.write(None);
        let mut again = Drafts::read(file.clone());
        assert_eq!(again.get(&key("ana")), Some(&with(&one, "")));
        // The messages of its chat may go: it is none of them.
        again.emptied(&key("ana"));
        assert_eq!(again.get(&key("ana")), Some(&with(&one, "")));

        // One that did not leave waits again, if there is room for it.
        assert!(again.put_recording(key("marta"), three.clone()));
        assert!(!again.put_recording(key("ana"), three.clone()) && !is_there(&three));
        // Of two chats that are one now there is one recording.
        again.renamed(&key("luis"), &key("ana"));
        assert_eq!(again.get(&key("ana")), Some(&with(&one, "and this")));
        assert!(is_there(&one) && !is_there(&two));
        // It goes with its chat.
        again.keep_only(|key| key.1 != "ana");
        assert!(!is_there(&one));
        // Without its file only the words are left.
        assert_eq!(Drafts::read(file.clone()).keys(), [key("luis")]);
        assert_eq!(Drafts::read(file.clone()).get(&key("luis")), Some(&text("and this")));
        done(&file);
    }

    #[test]
    fn a_file_that_cannot_be_read_costs_no_more_than_it_has() {
        let file = file("broken");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for broken in ["{ not json", "{\"text\": 1}", "\u{0}"] {
            std::fs::write(&file, broken).unwrap();
            assert!(Drafts::read(file.clone()).keys().is_empty(), "{broken:?}");
        }
        // One entry, or the message in it, does not take the others along.
        let entries = json!([
            { "chat": "ana", "text": "without an account" },
            { "account": "a", "chat": "luis", "text": "kept", "reply": { "of": "another version" } },
            { "account": "a", "chat": "marta", "text": "", "edit": { "message": 7, "text": "changed" } },
            5,
        ]);
        std::fs::write(&file, entries.to_string()).unwrap();
        let mut drafts = Drafts::read(file.clone());
        assert_eq!((drafts.take(&key("luis")), drafts.take(&key("marta"))), (Some(text("kept")), Some(text("changed"))));
        assert!(drafts.keys().is_empty());
        // The next one is written over it.
        drafts.put(key("ana"), text("new"));
        drafts.write(None);
        assert_eq!(Drafts::read(file.clone()).keys(), [key("ana")]);
        done(&file);
    }

    #[test]
    fn it_is_written_one_second_after_the_last_change() {
        let last = Instant::now();
        let after = |ms| rest(last, last + Duration::from_millis(ms));
        assert_eq!(after(0), Some(QUIET));
        assert_eq!(after(400), Some(Duration::from_millis(600)));
        assert_eq!(after(999), Some(Duration::from_millis(1)));
        assert_eq!((after(1000), after(5000)), (None, None));
        // A clock that has not moved on yet.
        assert_eq!(rest(last + QUIET, last), Some(QUIET));
    }
}
