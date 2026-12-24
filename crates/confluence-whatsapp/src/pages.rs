//! What is known of a chat, for its page and for the lists of its members. The
//! page is there at once with what is known here; when the network knew more,
//! the service is told that it changed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use confluence_core::backend::MemberPage;
use confluence_core::model::*;
use whatsapp_rust::http::{HttpRequest, HttpStatusError};
use whatsapp_rust::prelude::*;
use whatsapp_rust::{ProfilePictureLookup, ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType, UserInfo};

use crate::names::{fold, matches};
use crate::shared::{Shared, check, lock, now_ms, safe_name};
use crate::store::{MemberRow, Names, clean};
use crate::jid;

/// A page asks the network again after this long.
const AGE: Duration = Duration::from_secs(60);
/// How long a page that is waited for waits for the network.
const PATIENCE: Duration = Duration::from_secs(5);
/// Members a page has at the most, and those that come with the one of a
/// group.
const MOST: u32 = 200;
const FIRST: u32 = 50;

/// Somebody in a list, before all there is to show of them is looked up.
struct Listed {
    row: MemberRow,
    names: Names,
    name: String,
}

fn rank(role: MemberRole) -> u8 {
    match role {
        MemberRole::Owner => 0,
        MemberRole::Admin => 1,
        MemberRole::Invited => 3,
        _ => 2,
    }
}

/// Fetches a picture of somebody into a file, unless it is there.
pub async fn fetch_picture(client: &Arc<Client>, url: &str, path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    let response = client.http_client().execute(HttpRequest::get(url)).await?;
    if response.status_code != 200 {
        return Err(HttpStatusError { status: response.status_code }).context("downloading a picture");
    }
    if response.body.is_empty() {
        bail!("a picture came empty");
    }
    Ok(tokio::fs::write(path, &response.body).await?)
}

impl Shared {
    // Pictures

    fn picture_file(&self, id: &str, picture: &str, full: bool) -> std::path::PathBuf {
        let size = if full { "full-" } else { "" };
        self.media_dir().join(format!("avatar-{size}{}-{}.jpg", safe_name(id), safe_name(picture)))
    }

    pub fn small_picture(&self, id: &str, picture: &str) -> std::path::PathBuf {
        self.picture_file(id, picture, false)
    }

    /// The picture of a person or a chat, if it is here, in one of its sizes.
    fn picture_here(&self, id: &str, full: bool) -> Option<String> {
        let (picture, _) = check("reading a picture", self.store.avatar(id))?;
        let path = self.picture_file(id, &picture?, full);
        path.exists().then(|| path.to_string_lossy().into_owned())
    }

    /// The small picture of a person or a chat.
    pub fn picture_of(&self, id: &str) -> Option<String> {
        self.host.get_chat(&self.account, id).and_then(|chat| chat.avatar).or_else(|| self.picture_here(id, false))
    }

    /// Forgets the large picture that went with an older one.
    pub fn drop_full_picture(&self, id: &str, picture: &str) {
        let _ = std::fs::remove_file(self.picture_file(id, picture, true));
    }

    /// Brings the large picture of a page. Returns whether it is another one.
    async fn full_picture(&self, client: &Arc<Client>, id: &str) -> Result<bool> {
        let jid = jid::parse(id).context("not a chat")?;
        let target = match jid::kind(id) {
            ChatKind::Direct => ProfilePictureTarget::Contact(&jid),
            ChatKind::Group => ProfilePictureTarget::Group(&jid),
            ChatKind::Channel => return Ok(false),
        };
        let known = self.store.avatar(id)?.and_then(|(picture, _)| picture);
        let have = known.filter(|picture| self.picture_file(id, picture, true).exists());
        let request = ProfilePictureRequest::new(target, ProfilePictureType::Full);
        let answer = client.pictures().lookup(request.existing_id(have.as_deref())).await?;
        let ProfilePictureLookup::Found(picture) = answer else { return Ok(false) };
        fetch_picture(client, &picture.url, &self.picture_file(id, &picture.id, true)).await?;
        if let Some(old) = have.filter(|old| *old != picture.id) {
            self.drop_full_picture(id, &old);
        }
        // The small one is looked up apart, and this one shows with it.
        let small = self.store.avatar(id)?.and_then(|(picture, _)| picture);
        if small.as_ref() != Some(&picture.id) {
            let _ = self.errands.send(crate::background::Errand::Avatar { id: id.to_string(), changed: true });
        }
        Ok(true)
    }

    // The page

    /// Tells that a page has changed, if it is the one that was opened last.
    pub fn page_changed(&self, id: &str) {
        if lock(&self.page).as_deref() == Some(id) {
            self.host.chat_info_changed(&self.account, id);
        }
    }

    /// The page of a chat as it is known here.
    pub fn page(&self, chat: &str) -> ChatInfo {
        let blank = ChatInfo {
            account: self.account.clone(),
            chat: chat.to_string(),
            name: self.host.get_chat(&self.account, chat).map_or_else(|| self.chat_name(chat), |chat| chat.name),
            picture: self.picture_here(chat, true).or_else(|| self.picture_of(chat)),
            ..ChatInfo::default()
        };
        match jid::kind(chat) {
            ChatKind::Direct => self.person_page(chat, blank),
            ChatKind::Group => self.group_page(chat, blank),
            ChatKind::Channel => blank,
        }
    }

    fn person_page(&self, id: &str, blank: ChatInfo) -> ChatInfo {
        let names = check("reading a name", self.store.names(id));
        let first = names.first.clone().or_else(|| names.contact.clone());
        let last = names.contact.as_deref().and_then(|whole| whole.strip_prefix(first.as_deref()?)).and_then(clean);
        ChatInfo {
            own_name: names.contact.as_ref().and(names.push.clone().or(names.business.clone())),
            phone: jid::number(id),
            username: names.username.clone(),
            about: names.about.clone().filter(|about| !about.trim().is_empty()),
            in_contacts: Some(names.contact.is_some()),
            first_name: first,
            last_name: last,
            presence: self.presence_of(id),
            settings: ChatSettings {
                disappearing: Some(check("reading a timer", self.store.timer(id))),
                ..ChatSettings::default()
            },
            ..blank
        }
    }

    fn group_page(&self, chat: &str, blank: ChatInfo) -> ChatInfo {
        let group = check("reading a group", self.store.group_row(chat));
        let facts = self.facts(chat);
        let people = check("reading the members", self.store.members(chat));
        let admins = people.iter().filter(|m| matches!(m.role, MemberRole::Admin | MemberRole::Owner)).count() as u32;
        let me = people.iter().find(|m| self.is_me(&m.user));
        let first = self.member_page(chat, None, MemberFilter::All, 0, FIRST);
        ChatInfo {
            about: group.description,
            about_by: group.description_by.map(|id| self.person(&id)),
            about_ts: group.description_ts,
            created: group.created,
            created_by: group.creator.map(|id| self.person(&id)),
            members: facts.size.or(Some(people.len() as u32).filter(|n| *n > 0)),
            admins: (!people.is_empty()).then_some(admins),
            first_members: (!people.is_empty()).then_some(first.members),
            my_role: facts.role,
            my_tag: me.and_then(|m| m.tag.clone()),
            main_link: self.link_of(chat).filter(|_| facts.is_admin()),
            parent: group.parent,
            settings: facts.settings,
            ..blank
        }
    }

    /// Whether somebody is there, as far as the network says it now.
    fn presence_of(&self, id: &str) -> Option<Presence> {
        lock(&self.present).as_ref().filter(|(whose, _)| whose == id).map(|(_, presence)| presence.clone())
    }

    /// Whether the network is to be asked about a page, and not again soon.
    fn is_due(&self, id: &str) -> bool {
        let mut asked = lock(&self.pages_asked);
        asked.retain(|_, at| at.elapsed() < AGE);
        !asked.contains_key(id) && asked.insert(id.to_string(), Instant::now()).is_none()
    }

    /// The page of a chat at once, and again when the network had more.
    pub fn open_page(self: &Arc<Self>, chat: &str) -> ChatInfo {
        *lock(&self.page) = Some(chat.to_string());
        let page = self.page(chat);
        if self.online().is_ok() && self.is_due(chat) {
            let (shared, chat) = (self.clone(), chat.to_string());
            self.runtime.spawn(async move { shared.renew(&chat, true).await });
        }
        page
    }

    /// Asks the network for what a page shows. `picture`: the large picture as
    /// well.
    async fn renew(&self, chat: &str, picture: bool) {
        let before = self.page(chat);
        let noted = |what: &str, done: Result<bool>| {
            if let Err(e) = done {
                log::info!("[whatsapp] {what} of a page: {e:#}");
            }
        };
        match jid::kind(chat) {
            ChatKind::Direct => noted("the person", self.ask_about(chat).await.map(|()| true)),
            ChatKind::Group => noted("the group", self.freshen(chat).await),
            ChatKind::Channel => return,
        }
        if picture && let Ok(client) = self.online() {
            noted("the picture", self.full_picture(&client, chat).await);
        }
        if self.page(chat) != before {
            self.host.chat_info_changed(&self.account, chat);
        }
    }

    /// Asks what somebody says about themselves.
    async fn ask_about(&self, id: &str) -> Result<()> {
        let person = jid::parse(id).context("not somebody on WhatsApp")?;
        if self.is_me(id) {
            return Ok(());
        }
        let answer = self.online()?.contacts().get_user_info(&[person]).await?;
        for info in answer.values() {
            self.user_apply(id, info);
        }
        Ok(())
    }

    /// Takes in what the network says of a person.
    pub fn user_apply(&self, id: &str, info: &UserInfo) {
        self.know(id, |names| {
            // What is not said is not for me to see any more.
            names.about = info.status.as_deref().and_then(clean);
            if info.username_error.is_none() {
                names.username = info.username.as_deref().and_then(clean);
            }
            if !info.is_business {
                (names.business, names.verified) = (None, false);
            }
        });
        self.learn_business(id, info.verified_name.as_ref(), None);
    }

    // Members

    /// The people of a group in the order they are shown, those with an open
    /// invitation at the end where I may take it back.
    fn listed(&self, chat: &str, filter: MemberFilter) -> Vec<Listed> {
        if !matches!(filter, MemberFilter::All | MemberFilter::Admins | MemberFilter::Contacts) {
            return Vec::new();
        }
        let mut rows = check("reading the members", self.store.members(chat));
        if filter == MemberFilter::All && self.facts(chat).is_admin() {
            let open = check("reading invitations", self.store.invitations(chat, now_ms()));
            let invited = |user| MemberRow { user, role: MemberRole::Invited, ..MemberRow::default() };
            rows.extend(open.into_iter().map(|i| invited(i.user)));
        }
        let mut names: HashMap<String, Names> = check("reading names", self.store.people()).into_iter().collect();
        let mut people: Vec<Listed> = rows
            .into_iter()
            .map(|row| {
                let names = names.remove(&row.user).unwrap_or_default();
                let known = || names.shown().unwrap_or_else(|| jid::fallback_name(&row.user));
                let name = if self.is_me(&row.user) { self.person(&row.user) } else { known() };
                Listed { row, names, name }
            })
            .filter(|p| match filter {
                MemberFilter::Admins => rank(p.row.role) < 2,
                MemberFilter::Contacts => p.names.contact.is_some(),
                _ => true,
            })
            .collect();
        people.sort_by_cached_key(|p| (rank(p.row.role), fold(p.name.trim_start_matches('~')), p.row.user.clone()));
        people
    }

    fn member_page(&self, chat: &str, query: Option<&str>, filter: MemberFilter, from: usize, most: u32) -> MemberPage {
        let mut people = self.listed(chat, filter);
        if let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) {
            people.retain(|p| {
                let address = jid::number(&p.row.user).or_else(|| p.names.address());
                matches(query, &p.name, address.as_deref(), p.row.tag.as_deref())
            });
        }
        let (total, most) = (people.len(), most.clamp(1, MOST) as usize);
        let members = people.into_iter().skip(from).take(most).map(|p| self.member(p)).collect();
        let next = from.checked_add(most).filter(|next| *next < total).map(|next| next.to_string());
        MemberPage { members, next, total: Some(total as u32) }
    }

    fn member(&self, p: Listed) -> Member {
        Member {
            avatar: self.picture_of(&p.row.user),
            admin: rank(p.row.role) < 2,
            me: self.is_me(&p.row.user),
            role: p.row.role,
            tag: p.row.tag,
            detail: jid::number(&p.row.user).or_else(|| p.names.address()),
            contact: p.names.contact.is_some(),
            name: p.name,
            id: p.row.user,
            ..Member::default()
        }
    }

    /// Waits for the list of a group nobody asked for yet.
    async fn meet(&self, chat: &str) {
        let known = !check("reading the members", self.store.members(chat)).is_empty();
        if known || jid::kind(chat) != ChatKind::Group {
            return;
        }
        match tokio::time::timeout(PATIENCE, self.freshen(chat)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => log::info!("[whatsapp] the members of a group: {e:#}"),
            Err(_) => log::info!("[whatsapp] the members of a group did not come in time"),
        }
    }

    /// A page of the people of a group.
    pub async fn members(
        &self,
        chat: &str,
        query: Option<&str>,
        filter: MemberFilter,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<MemberPage> {
        let from = cursor.map_or(Ok(0), str::parse).context("not a place in the list")?;
        self.meet(chat).await;
        Ok(self.member_page(chat, query, filter, from, limit))
    }

    /// The same as a page in short.
    pub async fn details(&self, chat: &str) -> Result<ChatDetails> {
        match jid::kind(chat) {
            ChatKind::Group => self.meet(chat).await,
            // What they say of themselves has to be in this one answer.
            ChatKind::Direct if self.online().is_ok() && self.is_due(chat) => {
                let _ = tokio::time::timeout(PATIENCE, self.renew(chat, false)).await;
            }
            _ => {}
        }
        let page = self.page(chat);
        let presence = page.presence.unwrap_or_default();
        Ok(ChatDetails {
            account: page.account,
            chat: page.chat,
            topic: page.about,
            member_count: page.members,
            members: if page.first_members.is_some() {
                let mut all = self.member_page(chat, None, MemberFilter::All, 0, MOST).members;
                all.retain(|m| m.role != MemberRole::Invited);
                all
            } else {
                Vec::new()
            },
            address: page.phone.or_else(|| page.username.map(|name| format!("@{name}"))),
            online: presence.online,
            last_seen: presence.last_seen,
        })
    }
}

#[cfg(test)]
mod tests;
