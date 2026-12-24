//! Who people are: the names they go by, the address book of the account, and
//! the chat with somebody who may not be in the list yet.
//!
//! The server is asked about one person at a time, and only about somebody the
//! user named. No address book is ever sent.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, Error, Result};
use confluence_core::backend::{ContactEdit, Refused, RetryAfter};
use confluence_core::model::*;
use whatsapp_rust::features::{CappingStatus, NewChatMessageCapping};
use whatsapp_rust::prelude::*;
use whatsapp_rust::types::events::{BusinessStatusUpdate, BusinessUpdateType, ContactUpdate};
use whatsapp_rust::{IsOnWhatsAppResult, UsernameLookup, VerifiedLevel, VerifiedName, schemas};

use crate::errors::{self, Failure};
use crate::shared::{Shared, check, now_ms};
use crate::store::{Names, clean};
use crate::worker::Job;
use crate::{appstate, jid, texts};

/// Messages of a person that get their new name, in each chat.
const SIGNED: u32 = 100;
/// How long the server's word on a number or a public name holds.
const WORD_KEPT: Duration = Duration::from_secs(3600);
/// How long the server gets to say how many chats may still be started.
const QUOTA_WITHIN: Duration = Duration::from_secs(10);
/// Most people a search brings.
const FOUND: usize = 100;

/// What the server says of a number or a public name: whose it is, that it is
/// nobody's, or why it does not tell.
pub type Looked = std::result::Result<Option<String>, &'static str>;

/// Text to compare by: small letters without the marks of the languages that
/// put them on letters of their own keyboards.
pub fn fold(text: &str) -> String {
    let plain = |c: char| match c {
        // Accents that stand for themselves.
        '\u{300}'..='\u{36f}' => None,
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => Some('a'),
        'ç' | 'ć' | 'č' => Some('c'),
        'è' | 'é' | 'ê' | 'ë' | 'ę' | 'ě' => Some('e'),
        'ì' | 'í' | 'î' | 'ï' | 'ı' => Some('i'),
        'ñ' | 'ń' | 'ň' => Some('n'),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => Some('o'),
        'š' | 'ś' | 'ş' => Some('s'),
        'ù' | 'ú' | 'û' | 'ü' | 'ů' => Some('u'),
        'ý' | 'ÿ' => Some('y'),
        'ž' | 'ź' | 'ż' => Some('z'),
        c => Some(c),
    };
    text.chars().flat_map(char::to_lowercase).filter_map(plain).collect()
}

/// The digits of what can only be a phone number.
fn typed_number(query: &str) -> Option<String> {
    let written = query.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '-' | '(' | ')' | '.'));
    jid::phone_digits(query).filter(|digits| written && digits.len() >= 8)
}

/// Whether a search is about this person.
pub fn matches(query: &str, name: &str, address: Option<&str>, tag: Option<&str>) -> bool {
    let asked = fold(query);
    let digits: String = query.chars().filter(char::is_ascii_digit).collect();
    let written = !digits.is_empty() && typed_part(query);
    fold(name).contains(&asked)
        || tag.is_some_and(|tag| fold(tag).contains(&asked))
        || address.is_some_and(|a| fold(a).contains(&asked) || (written && a.contains(&digits)))
}

/// Whether this may be a piece of a phone number.
fn typed_part(query: &str) -> bool {
    query.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '-' | '(' | ')' | '.'))
}

/// Takes in what the network vouches for of a business.
fn vouched(names: &mut Names, word: &VerifiedName) {
    if let Some(name) = word.name.as_deref().and_then(clean) {
        names.business = Some(name);
    }
    if let Some(level) = &word.verified_level {
        names.verified = *level == VerifiedLevel::High;
    }
}

/// Why no more chats can be started for now, if the server says so.
fn used_up(quota: &NewChatMessageCapping, now: Timestamp) -> Option<Failure> {
    let ends = quota.cycle_end_timestamp.filter(|s| *s > 0).map(|s| s * 1000);
    let over = ends.is_some_and(|ends| ends <= now);
    (quota.capping_status == Some(CappingStatus::Capped) && !over)
        .then(|| Failure { retry_at: ends, ..Failure::new(fail::ACCOUNT, texts::RESTRICTED) })
}

/// A refusal with its end where whoever asked finds it.
fn until(why: Failure) -> Error {
    match why.retry_at {
        Some(at) => {
            let left = Duration::from_millis((at - now_ms()).max(1000).unsigned_abs());
            Error::from(RetryAfter(left)).context(why.sentence)
        }
        None => Refused(why.sentence).into(),
    }
}

/// How a name is kept in the address book: whole, and the first one alone.
fn written(first: &str, last: Option<&str>) -> Option<(String, String)> {
    let (first, last) = (first.trim(), last.unwrap_or_default().trim());
    let whole = [first, last].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    clean(&whole).map(|whole| (whole, if first.is_empty() { last.to_string() } else { first.to_string() }))
}

impl Shared {
    // Names

    /// Changes what is known of a person and shows what comes of it.
    pub fn know(&self, id: &str, change: impl FnOnce(&mut Names)) {
        let before = self.person(id);
        if check("saving a name", self.store.change_names(id, change)) {
            self.renamed(id, &before);
        }
    }

    /// Saves names of a person and shows them.
    pub fn learn_names(&self, id: &str, contact: Option<&str>, push: Option<&str>) {
        let before = self.person(id);
        if check("saving a name", self.store.set_names(id, contact, push)) {
            self.renamed(id, &before);
        }
    }

    /// Something of a person changed, and maybe what they are called.
    fn renamed(&self, id: &str, before: &str) {
        self.refresh_name(id);
        if self.person(id) != before {
            self.sign_again(id);
        }
        self.page_changed(id);
    }

    /// Puts the name of a person on the last messages they wrote in each chat.
    pub fn sign_again(&self, id: &str) {
        if self.is_me(id) {
            return;
        }
        let name = self.person(id);
        let from: Vec<String> = [id.to_string()].into_iter().chain(self.store.lid_of(id)).collect();
        let written = check("reading messages", self.store.written_by(&from, SIGNED));
        let messages: Vec<Message> = written
            .iter()
            .filter_map(|(chat, message)| self.host.get_message(&self.account, chat, message))
            .filter(|m| !m.outgoing && (m.sender_name != name || m.sender != id))
            .map(|m| Message { sender: id.to_string(), sender_name: name.clone(), ..m })
            .collect();
        if !messages.is_empty() {
            self.host.upsert_messages(messages);
        }
    }

    /// Takes in what the account's address book says of somebody.
    pub fn on_contact(&self, c: &ContactUpdate) {
        let said = &c.action;
        for other in [&said.lid_jid, &said.pn_jid].into_iter().flatten() {
            if let Some(j) = jid::parse(other) {
                self.learn_pair(&c.jid, &j);
            }
        }
        let addresses = [Some(c.jid.clone()), None];
        self.on_card(addresses, said.full_name.as_deref(), said.first_name.as_deref(), said.username.as_deref());
    }

    /// Takes in one entry of the address book, with the addresses it has.
    pub fn on_card(&self, addresses: [Option<Jid>; 2], whole: Option<&str>, first: Option<&str>, username: Option<&str>) {
        if let [Some(one), Some(other)] = &addresses {
            self.learn_pair(one, other);
        }
        let Some(address) = addresses.into_iter().flatten().next() else { return };
        let first = first.and_then(clean);
        let whole = whole.and_then(clean).or_else(|| first.clone());
        let username = username.and_then(clean);
        self.know(&self.canonical(&address), |names| {
            if whole.is_some() {
                (names.contact, names.first) = (whole, first);
            }
            names.username = username.or(names.username.take());
        });
    }

    /// Somebody is no longer in the address book. What they call themselves
    /// stays.
    pub fn not_in_contacts(&self, id: &str) {
        self.know(id, |names| (names.contact, names.first) = (None, None));
    }

    pub fn on_business(&self, b: &BusinessStatusUpdate) {
        let id = self.canonical(b.target_jid.as_ref().unwrap_or(&b.jid));
        if b.update_type == BusinessUpdateType::RemovedAsBusiness {
            return self.know(&id, |names| (names.business, names.verified) = (None, false));
        }
        if let Some(name) = b.verified_name.as_deref().and_then(clean) {
            self.know(&id, |names| names.business = Some(name));
        }
    }

    /// Takes in what the network says of a business and what somebody's public
    /// name is.
    pub fn learn_business(&self, id: &str, word: Option<&VerifiedName>, username: Option<&str>) {
        if word.is_none() && username.is_none() {
            return;
        }
        self.know(id, |names| {
            if let Some(word) = word {
                vouched(names, word);
            }
            names.username = username.and_then(clean).or(names.username.take());
        });
    }

    // The lists of people

    /// How the user would recognise somebody: by number, or else by the public
    /// name. An address that hides the number says so of neither.
    pub fn address_of(&self, id: &str) -> Option<String> {
        jid::number(id).or_else(|| check("reading a name", self.store.names(id)).address())
    }

    /// Somebody as the lists of people show them.
    pub fn contact(&self, id: &str) -> Contact {
        let chat = self.host.get_chat(&self.account, id);
        Contact {
            account: self.account.clone(),
            id: id.to_string(),
            name: self.person(id),
            detail: self.address_of(id),
            avatar: self.picture_of(id),
            chat: chat.map(|chat| chat.id),
            frequent: false,
            needs: None,
        }
    }

    /// The people that are here: those of the address book and of the chats,
    /// or everybody whose name or number has the words of a search in it.
    fn known_people(&self, query: Option<&str>) -> Vec<Contact> {
        let chats = check("reading chats", self.store.chats());
        let chats: HashSet<String> = chats.into_iter().filter(|id| jid::kind(id) == ChatKind::Direct).collect();
        let mut people = check("reading names", self.store.people());
        let unnamed: Vec<_> = chats.iter().filter(|id| !people.iter().any(|(known, _)| known == *id)).cloned().collect();
        people.extend(unnamed.into_iter().map(|id| (id, Names::default())));
        people.retain(|(id, names)| {
            let name = names.shown().unwrap_or_else(|| jid::fallback_name(id));
            let address = jid::number(id).or_else(|| names.address());
            match query {
                _ if self.is_me(id) => false,
                Some(query) => matches(query, &name, address.as_deref(), names.push.as_deref()),
                None => names.contact.is_some() || chats.contains(id),
            }
        });
        let saved = |names: &Names| names.contact.is_some();
        people.sort_by_cached_key(|(id, names)| (!saved(names), fold(&names.shown().unwrap_or_default()), id.clone()));
        if query.is_some() {
            people.truncate(FOUND);
        }
        people.iter().map(|(id, _)| self.contact(id)).collect()
    }

    /// The people of the account, or those a search is about. A whole phone
    /// number and a public name are looked up on the network.
    pub async fn find_people(&self, query: Option<&str>) -> Result<Vec<Contact>> {
        let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) else { return Ok(self.known_people(None)) };
        if let Some(name) = query.strip_prefix('@') {
            return Ok(self.find_named(name).await?.iter().map(|id| self.contact(id)).collect());
        }
        let mut found = self.known_people(Some(query));
        if let Some(digits) = typed_number(query)
            && !found.iter().any(|c| c.detail.as_deref() == Some(&format!("+{digits}")))
        {
            match self.whose_number(&digits, true).await {
                Ok(Some(id)) => found.insert(0, self.contact(&id)),
                Ok(None) => {}
                // What is known here is an answer too.
                Err(e) => log::info!("[whatsapp] a number was not looked up: {e:#}"),
            }
        }
        Ok(found)
    }

    /// Has the worker learn that two addresses are one person, in order with
    /// their messages, and returns what that person is filed under.
    fn one_person(&self, address: &Jid, others: [Option<&Jid>; 2]) -> String {
        let pairs: Vec<_> = others.into_iter().flatten().filter_map(|other| jid::lid_pair(address, other)).collect();
        let id = pairs.first().map_or_else(|| self.canonical(address), |(_, number)| number.clone());
        if !pairs.is_empty() {
            let _ = self.jobs.try_send(Job::Learned(pairs));
        }
        id
    }

    fn number_apply(&self, answer: &[IsOnWhatsAppResult]) -> Option<String> {
        let found = answer.iter().find(|r| r.is_registered)?;
        let id = self.one_person(&found.jid, [found.lid.as_ref(), found.pn_jid.as_ref()]);
        self.learn_business(&id, found.verified_name.as_ref(), found.username.as_deref());
        Some(id)
    }

    /// Asks the server about somebody, one at a time, unless it said so not
    /// long ago. `search`: the user may still be writing, so of several that
    /// wait only the last is asked about, the others were on the way to it.
    /// `None` for one of those: nobody was asked.
    async fn look_up_person<F: Future<Output = Result<Looked>>>(
        &self,
        what: &str,
        search: bool,
        ask: impl FnOnce(Arc<Client>) -> F,
    ) -> Result<Option<Looked>> {
        let turn = search.then(|| self.searches.fetch_add(1, Ordering::Relaxed) + 1);
        let mut known = self.looked_up.lock().await;
        known.retain(|_, (at, _)| at.elapsed() < WORD_KEPT);
        if let Some((_, said)) = known.get(what) {
            // Their number may have become known since.
            return Ok(Some(said.clone().map(|id| id.map(|id| self.store.canonical(&id)))));
        }
        if turn.is_some_and(|turn| self.searches.load(Ordering::Relaxed) != turn) {
            return Ok(None);
        }
        let said = ask(self.online()?).await?;
        known.insert(what.to_string(), (Instant::now(), said.clone()));
        Ok(Some(said))
    }

    /// Whose a number is. Of a search that was overtaken by another one there
    /// is nobody to show; whoever has to know is always told.
    async fn whose_number(&self, digits: &str, search: bool) -> Result<Option<String>> {
        let ask = async |client: Arc<Client>| {
            let answer = client.contacts().is_on_whatsapp(&[Jid::pn(digits)]).await.map_err(errors::refused)?;
            Ok(Ok(self.number_apply(&answer)))
        };
        let said = self.look_up_person(digits, search, ask).await?;
        said.unwrap_or(Ok(None)).map_err(|why| Refused(why.into()).into())
    }

    /// Who has a public name: exactly that one, or nobody.
    async fn find_named(&self, name: &str) -> Result<Option<String>> {
        let ask = async |client: Arc<Client>| {
            let answer = client.contacts().find_by_username(name, None).await.map_err(errors::refused)?;
            Ok(self.username_apply(name, &answer))
        };
        match self.look_up_person(&format!("@{}", name.to_ascii_lowercase()), true, ask).await {
            Ok(Some(said)) => return said.map_err(|why| Refused(why.into()).into()),
            Ok(None) => {}
            // Not every account may ask.
            Err(e) => log::info!("[whatsapp] a public name was not looked up: {e:#}"),
        }
        let people = check("reading names", self.store.people());
        let mine = |names: &Names| names.username.as_deref().is_some_and(|own| own.eq_ignore_ascii_case(name));
        Ok(people.into_iter().find(|(_, names)| mine(names)).map(|(id, _)| id))
    }

    fn username_apply(&self, name: &str, answer: &UsernameLookup) -> Looked {
        match answer {
            UsernameLookup::Found(user) => {
                let id = self.one_person(&user.jid, [user.pn_jid.as_ref(), None]);
                self.learn_business(&id, user.verified_name.as_ref(), Some(user.username.as_deref().unwrap_or(name)));
                Ok(Some(id))
            }
            UsernameLookup::KeyRequired { .. } => Err(texts::KEY_NEEDED),
            _ => Ok(None),
        }
    }

    // The address book

    /// Saves somebody in the address book of the account and of its phone.
    /// Returns the chat with them.
    pub async fn save_contact(&self, edit: &ContactEdit) -> Result<String> {
        let id = match (&edit.user, &edit.phone) {
            (Some(user), _) => self.canonical(&jid::parse(user).context("not a WhatsApp contact")?),
            (None, Some(phone)) => self.registered(phone).await?,
            (None, None) => return Err(Refused(texts::NO_NUMBER.into()).into()),
        };
        let address = jid::parse(&id).filter(|j| jid::number(&jid::bare(j)).is_some());
        let address = address.ok_or_else(|| Refused(texts::NO_NUMBER.into()))?;
        let (whole, first) =
            written(&edit.first, edit.last.as_deref()).ok_or_else(|| Refused(texts::NAME_EMPTY.into()))?;
        let names = (whole.clone(), first.clone());
        let save = |client: Arc<Client>| async move {
            client.chat_actions().save_contact(&address, Some(names.0), Some(names.1), true).await
        };
        let apply = |()| self.know(&id, |n| (n.contact, n.first) = (Some(whole), Some(first)));
        appstate::write(self, schemas::CONTACT.collection, save, apply).await?;
        self.update_chat(&id, |_| {});
        Ok(id)
    }

    /// Takes somebody out of the address book. Their chat stays.
    pub async fn remove_contact(&self, user: &str) -> Result<()> {
        let id = self.canonical(&jid::parse(user).context("not a WhatsApp contact")?);
        jid::number(&id).ok_or_else(|| Refused(texts::NO_NUMBER.into()))?;
        let address = jid::parse(&id).context("not a WhatsApp contact")?;
        let remove = |client: Arc<Client>| async move { client.chat_actions().remove_contact(&address).await };
        appstate::write(self, schemas::CONTACT.collection, remove, |()| self.not_in_contacts(&id)).await
    }

    /// The person behind a number the user wrote.
    async fn registered(&self, phone: &str) -> Result<String> {
        let nobody = || Error::from(Refused(texts::NOT_ON_WHATSAPP.into()));
        let digits = jid::phone_digits(phone).ok_or_else(nobody)?;
        self.whose_number(&digits, false).await?.ok_or_else(nobody)
    }

    // The chat with somebody

    /// The chat with a person, in the list from now on.
    pub async fn start_chat(&self, contact: &str) -> Result<String> {
        let id = if contact.contains('@') {
            let person = jid::parse(contact).filter(|j| jid::is_chat(j) && jid::kind(&jid::bare(j)) == ChatKind::Direct);
            self.canonical(&person.context("not a WhatsApp contact")?)
        } else {
            self.registered(contact).await?
        };
        if self.is_first_message(&id) {
            self.may_start().await?;
        }
        self.update_chat(&id, |_| {});
        Ok(id)
    }

    /// Refuses while WhatsApp lets the account write to nobody new.
    async fn may_start(&self) -> Result<()> {
        if let Some(why) = self.restriction() {
            return Err(until(why));
        }
        let Ok(client) = self.online() else { return Ok(()) };
        let mex = client.mex();
        match tokio::time::timeout(QUOTA_WITHIN, mex.fetch_new_chat_message_capping_info()).await {
            Ok(Ok(quota)) => match used_up(&quota, now_ms()) {
                Some(why) => Err(until(why)),
                None => Ok(()),
            },
            // The first message is still refused if it has to be.
            Ok(Err(e)) => {
                log::info!("[whatsapp] asking how many chats may be started: {e}");
                Ok(())
            }
            Err(_) => Ok(()),
        }
    }
}

#[cfg(test)]
pub mod tests;
