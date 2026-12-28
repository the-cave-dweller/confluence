//! One WhatsApp route per profile. Only the user unit dedicated to the
//! WhatsApp bridge can be managed, and only with explicit opt-in. A remote
//! homeserver still syncs the rooms. We keep their history and isolate them
//! here, without leaving rooms, revoking devices or logging out.
use super::*;
use WhatsappMode::{Arton, Bridge, Matrix};
use confluence_core::network::normalize;
use serde_json::Value;
use std::process::Stdio;
use tokio::process::Command;

pub(super) const INACTIVE: &str = "Choose the matching WhatsApp connection in Settings";
const BUSY: &str = "Wait for the WhatsApp call or transfer to finish";
const SERVICE_ERROR: &str = "Could not switch the local mautrix-whatsapp.service";
const UNIT: &str = "mautrix-whatsapp.service";

/// Small index for the events, transfers and outgoing queue. These can
/// already hold the store lock, so they cannot look a room up in SQLite.
#[derive(Default)]
pub(super) struct Routes {
    pub mode: WhatsappMode,
    /// The chats of the application in ARTON are shown.
    pub native: bool,
    pub changing: bool,
    accounts: HashMap<String, Protocol>,
    portals: HashMap<String, HashSet<String>>,
}

/// Whether the chats of the application in ARTON are to be here.
pub(super) fn shows_native(settings: &Settings) -> bool {
    settings.uses(native::ACCOUNT, Protocol::Whatsapp)
}

fn whatsapp(id: &str) -> bool {
    normalize(id) == "whatsapp"
}

impl Routes {
    pub fn new(settings: &Settings) -> Self {
        Self { mode: settings.accounts.whatsapp, native: shows_native(settings), ..Self::default() }
    }

    pub fn account(&mut self, id: &str, protocol: Protocol) {
        self.accounts.insert(id.to_owned(), protocol);
    }

    pub fn forget(&mut self, id: &str) {
        self.accounts.remove(id);
        self.portals.remove(id);
    }

    pub fn remember(&mut self, chat: &Chat) {
        if matches!(self.accounts.get(&chat.account), Some(Protocol::Telegram | Protocol::Whatsapp)) {
            return;
        }
        if chat.network.as_deref().is_some_and(whatsapp) || chat.mirror.as_ref().is_some_and(|m| whatsapp(&m.network)) {
            self.portals.entry(chat.account.clone()).or_default().insert(chat.id.clone());
        } else if let Some(set) = self.portals.get_mut(&chat.account) {
            set.remove(&chat.id);
        }
    }

    pub fn direct(&self, account: &str) -> bool {
        self.accounts.get(account) == Some(&Protocol::Whatsapp)
    }

    fn route(&self, account: &str, chat: &str) -> Option<WhatsappMode> {
        if account == native::ACCOUNT {
            Some(Arton)
        } else if self.direct(account) {
            Some(Bridge)
        } else if self.portals.get(account).is_some_and(|set| set.contains(chat)) {
            Some(Matrix)
        } else {
            None
        }
    }

    pub fn allowed(&self, account: &str, chat: &str) -> bool {
        self.route(account, chat).is_none_or(|required| !self.changing && self.mode == required && (required != Arton || self.native))
    }

    pub fn project(&self, account: &mut Account) {
        if self.mode != Matrix {
            account.bridges.retain(|b| !whatsapp(&b.network));
        }
        if account.protocol == Protocol::Whatsapp && !self.allowed(&account.id, "") {
            account.state = AccountState::Offline;
        }
    }

    pub fn publish(&mut self, event: &mut Event) -> bool {
        match event {
            Event::Account { account } => self.project(account),
            Event::ChatRenamed { chat, .. } | Event::Chat { chat } => {
                self.remember(chat);
                return self.allowed(&chat.account, &chat.id);
            }
            Event::Messages { account, chat, .. }
            | Event::MessageRemoved { account, chat, .. }
            | Event::Typing { account, chat, .. }
            | Event::Recording { account, chat, .. }
            | Event::OpenChat { account, chat }
            | Event::Activity { account, chat, .. } => return self.allowed(account, chat),
            Event::Transfer { transfer } => return self.allowed(&transfer.account, &transfer.chat),
            Event::Call { call } if !matches!(call.state, CallState::Ended { .. }) => return self.allowed(&call.account, &call.chat),
            _ => {}
        }
        true
    }
}

fn simulated() -> bool {
    cfg!(test) || std::env::var("CONFLUENCE_DEMO").is_ok_and(|v| v == "1")
}

/// Never act on a system-wide unit, alter enablement or run a user-supplied
/// command. The managed unit must belong exclusively to this profile.
async fn service(on: bool) -> Result<()> {
    if simulated() {
        return Ok(());
    }
    let mut task = Command::new("systemctl");
    task.args(["--user", "--no-ask-password", if on { "start" } else { "stop" }, UNIT])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if !matches!(tokio::time::timeout(Duration::from_secs(20), task.status()).await, Ok(Ok(status)) if status.success()) {
        bail!(SERVICE_ERROR);
    }
    Ok(())
}

/// Preserve the actual state even when the user has just opted in, so a
/// denied ARTON request or failed settings write can restore it.
async fn service_running() -> Result<bool> {
    if simulated() {
        return Ok(false);
    }
    let mut task = Command::new("systemctl");
    task.args(["--user", "--no-ask-password", "show", "--property=LoadState,ActiveState", UNIT])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(5), task.output()).await else { bail!(SERVICE_ERROR) };
    let state = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || !state.lines().any(|s| s == "LoadState=loaded") {
        bail!(SERVICE_ERROR);
    }
    match state.lines().find_map(|s| s.strip_prefix("ActiveState=")) {
        Some("active" | "reloading" | "activating") => Ok(true),
        Some("failed" | "inactive" | "deactivating") => Ok(false),
        _ => bail!(SERVICE_ERROR),
    }
}

impl Hub {
    pub(crate) fn whatsapp_mode(&self) -> WhatsappMode {
        let routes = lock(&self.routes);
        if routes.changing { WhatsappMode::None } else { routes.mode }
    }

    pub(crate) fn active_chat(&self, account: &str, chat: &str) -> bool {
        lock(&self.routes).allowed(account, chat)
    }

    pub(crate) fn require_chat(&self, account: &str, chat: &str) -> Result<()> {
        if !self.active_chat(account, chat) {
            bail!(INACTIVE);
        }
        Ok(())
    }

    /// Stale actions (including requests from an older interface) cannot
    /// operate on conversations or sticker targets of another route.
    pub(super) fn check_route(&self, request: &Request) -> Result<()> {
        use Request::*;
        let routes = lock(&self.routes);
        let selected = |m| !routes.changing && routes.mode == m;
        let allowed = match request {
            Login { start: LoginStart::WhatsappCode { .. } | LoginStart::WhatsappQr } => selected(Bridge),
            Login { start: LoginStart::Network { network, .. } } if whatsapp(network) => selected(Matrix),
            SetPackNetwork { network: Protocol::Whatsapp, .. } => selected(Bridge) || selected(Arton),
            FileSticker { network: Protocol::Whatsapp, .. }
            | UnfileSticker { network: Protocol::Whatsapp, .. } => selected(Bridge),
            SaveSticker { network: Some(Protocol::Whatsapp), .. } if !selected(Bridge) => false,
            Forward { account, chat, to_account, to_chat, .. } => routes.allowed(account, chat) && routes.allowed(to_account, to_chat),
            Send { account, chat, options, .. } => {
                routes.allowed(account, chat) && options.reply_chat.as_ref().is_none_or(|other| routes.allowed(account, other))
            }
            GetMessages { account, chat, .. }
            | LoadOlder { account, chat }
            | SendText { account, chat, .. }
            | SendMedia { account, chat, .. }
            | SendFiles { account, chat, .. }
            | Resend { account, chat, .. }
            | RetrySend { account, chat, .. }
            | EditMessage { account, chat, .. }
            | DeleteMessage { account, chat, .. }
            | SearchMessages { account, chat: Some(chat), .. }
            | ListMedia { account, chat, .. }
            | React { account, chat, .. }
            | MarkRead { account, chat }
            | Typing { account, chat, .. }
            | FetchMedia { account, chat, .. }
            | CancelTransfer { account, chat, .. }
            | MarkPlayed { account, chat, .. }
            | DropMedia { account, chat, .. }
            | SetChatMuted { account, chat, .. }
            | SetChatKeepMedia { account, chat, .. }
            | SetChatPinned { account, chat, .. }
            | SetChatArchived { account, chat, .. }
            | DeleteChat { account, chat, .. }
            | SetChatUnread { account, chat, .. }
            | ClearChat { account, chat, .. }
            | LeaveChat { account, chat, .. }
            | Report { account, chat, .. }
            | SetBlocked { account, user: chat, .. }
            | SetDraft { account, chat, .. }
            | ChatDetails { account, chat }
            | Administer { account, chat, .. }
            | Focus { chat: Some((account, chat)) }
            | Call { account, action: CallAction::Start { chat, .. } }
            | SaveSticker { account, chat, .. }
            | SendSticker { account, chat, .. } => routes.allowed(account, chat),
            ListContacts { account, .. }
            | StartChat { account, .. }
            | CreateGroup { account, .. }
            | SearchMessages { account, .. }
            | Call { account, .. }
            | ReconnectAccount { account } => routes.allowed(account, ""),
            _ => true,
        };
        if !allowed {
            bail!(INACTIVE);
        }
        Ok(())
    }

    pub(super) fn restore_routes(&self) -> Result<Vec<crate::store::StoredAccount>> {
        let store = lock(&self.store);
        let accounts = store.accounts()?;
        let mut portals = store.whatsapp_portals()?;
        let mut routes = lock(&self.routes);
        for account in &accounts {
            routes.account(&account.id, account.protocol);
            if matches!(account.protocol, Protocol::Whatsapp | Protocol::Telegram) {
                portals.remove(&account.id);
            }
        }
        routes.portals = portals;
        Ok(accounts)
    }

    /// Establish the local service state before the direct device could
    /// reconnect. Never prompt for or reacquire Android access on startup.
    pub(crate) async fn restore_local_bridge(&self) {
        let settings = self.settings().accounts;
        if settings.whatsapp_service
            && let Err(e) = service(settings.whatsapp == Matrix).await
        {
            log::warn!("[whatsapp] {e}");
            // A dedicated bridge that may still be running must not race
            // another login. Offer the chooser again in this session.
            if matches!(settings.whatsapp, Bridge | Matrix) {
                lock(&self.settings).accounts.whatsapp = WhatsappMode::None;
                lock(&self.routes).mode = WhatsappMode::None;
            }
        }
    }

    /// Update views without deleting a single local conversation. When a
    /// transition is rejected, restore the previous view including any new
    /// events received while waiting for ARTON.
    pub(super) fn refresh_routes(&self, old: WhatsappMode) {
        let accounts: Vec<_> = lock(&self.accounts).iter().filter(|e| !e.provisional).map(|e| e.account.clone()).collect();
        for account in accounts {
            if account.bridges.iter().any(|b| whatsapp(&b.network)) {
                self.emit(Event::Account { account });
            }
        }
        let chats = lock(&self.store).chats(None).unwrap_or_default();
        for chat in chats {
            let route = lock(&self.routes).route(&chat.account, &chat.id);
            let Some(route) = route else { continue };
            if self.active_chat(&chat.account, &chat.id) {
                self.emit(Event::Chat { chat });
            } else if route == old {
                self.withdraw(&chat.account, &chat.id);
                self.drop_downloads_of_chat(&chat.account, &chat.id);
                let mut focus = lock(&self.focus);
                if focus.as_ref().is_some_and(|(a, c)| a == &chat.account && c == &chat.id) {
                    *focus = None;
                }
                self.emit(Event::ChatRemoved { account: chat.account, chat: chat.id });
            }
        }
        self.kick_account(None);
        self.sync_kick.notify_one();
        self.tell_packs();
    }

    async fn save_changes(&self, changes: Value) -> Result<Reply> {
        self.blocking(move |hub| {
            hub.change_settings(|current| {
                settings::merged(current, &changes).map_err(|e| {
                    log::warn!("[hub] a change of the settings was refused: {e:#}");
                    anyhow!("This is not a valid setting")
                })
            })
        })
        .await
    }

    /// Settings from different interfaces arrive concurrently. Block only the
    /// WhatsApp routes during the handoff, never the Matrix transport.
    pub(super) async fn set_settings(&self, changes: Value) -> Result<Reply> {
        let _turn = self.mode_turn.lock().await;
        let old = self.settings();
        let new = settings::merged(&old, &changes).map_err(|_| anyhow!("This is not a valid setting"))?;
        let (before, after) = (old.accounts.whatsapp, new.accounts.whatsapp);
        let explicit = changes.pointer("/accounts/whatsapp").is_some();
        let switch = before != after;
        let (shown, shows) = (shows_native(&old), shows_native(&new));
        let turned = switch || shown != shows;
        let manage = new.accounts.whatsapp_service && (switch || !old.accounts.whatsapp_service || explicit);
        let claim = after == Arton && (turned || explicit);
        let release = before == Arton && switch;
        if !turned && !manage && !claim {
            return self.save_changes(changes).await;
        }
        if turned {
            lock(&self.routes).changing = true;
            if self.outbox.whatsapp_busy(self)
                || self.whatsapp_copying()
                || lock(&self.calls).values().any(|c| !self.active_chat(&c.account, &c.chat))
            {
                lock(&self.routes).changing = false;
                bail!(BUSY);
            }
            if before == Bridge || shown {
                self.suspend_whatsapp().await;
            }
        }
        let mut claimed = false;
        let mut restore_service = None;
        let result = async {
            if manage {
                let was = service_running().await?;
                if was != (after == Matrix) {
                    restore_service = Some(was);
                    service(after == Matrix).await?;
                }
            }
            let fake = std::env::var_os("CONFLUENCE_DEMO_ARTON").is_some();
            if (claim || release) && (!simulated() || fake) {
                let already = crate::official::active().await;
                crate::official::change(claim).await?;
                claimed = claim && !already;
                if shows {
                    crate::official::allow_chats().await?;
                }
            }
            self.save_changes(changes).await
        }
        .await;
        if result.is_err() {
            if claimed && let Err(e) = crate::official::change(false).await {
                log::warn!("[whatsapp] releasing ARTON: {e}");
            }
            if let Some(was) = restore_service
                && let Err(e) = service(was).await
            {
                log::warn!("[whatsapp] restoring local bridge: {e}");
            }
            if turned {
                lock(&self.routes).changing = false;
                if before == Bridge || shown {
                    let mut stopped = old.clone();
                    stopped.accounts.whatsapp = WhatsappMode::None;
                    self.pause_and_go_on(&stopped, &old);
                }
                self.refresh_routes(before);
            }
        }
        result
    }

    /// Lists the application in ARTON as an account while it is the one in use.
    pub(super) fn add_native(&self, settings: &Settings) {
        let known = lock(&self.accounts).iter().any(|e| e.account.id == native::ACCOUNT);
        if known || settings.accounts.whatsapp != Arton {
            return;
        }
        let account = Account {
            label: "ARTON".into(),
            display_name: Some("WhatsApp".into()),
            state: if self.is_paused(native::ACCOUNT) { AccountState::Offline } else { AccountState::Connecting },
            calls: false,
            ..new_account(native::ACCOUNT, Protocol::Whatsapp)
        };
        let entry = Entry::new(account.clone(), false);
        let link = entry.link.clone();
        lock(&self.accounts).push(entry);
        lock(&self.routes).account(native::ACCOUNT, Protocol::Whatsapp);
        if let Err(e) = lock(&self.store).save_account(&account) {
            log::error!("[hub] saving the account of ARTON: {e:#}");
        }
        self.emit(Event::Account { account });
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(self.arc().settle(native::ACCOUNT.into(), link));
        }
    }

    async fn suspend_whatsapp(&self) {
        let flows: Vec<_> =
            lock(&self.flows).iter().filter(|(_, flow)| lock(&self.routes).direct(&flow.account)).map(|(id, _)| *id).collect();
        for flow in flows {
            self.cancel_login(flow);
        }
        let links: Vec<_> = lock(&self.accounts)
            .iter_mut()
            .filter(|e| !e.provisional && e.account.protocol == Protocol::Whatsapp)
            .map(|e| {
                e.let_go();
                (e.account.id.clone(), e.link.clone())
            })
            .collect();
        for (id, link) in links {
            self.set_state(&id, AccountState::Offline);
            self.drop_downloads_of(&id);
            self.arc().settle(id, link).await;
        }
    }
}

#[cfg(test)]
#[allow(clippy::await_holding_lock)]
mod tests {
    use super::*;
    use crate::hub::tests::{Fake, fresh, hub, hub_and_notes, link, set, text, told};
    use crate::stickers::tests::ENV;
    use serde_json::json;

    fn choose(mode: &str) -> Value {
        json!({"accounts":{"whatsapp":mode}})
    }

    fn room(id: &str, network: Option<&str>) -> Chat {
        Chat { account: "matrix-1".into(), id: id.into(), network: network.map(str::to_owned), ..Chat::default() }
    }

    async fn listed(hub: &Hub) -> Vec<String> {
        let Reply::Chats { chats, .. } = hub.handle(Request::ListChats { account: None }).await else { panic!() };
        let mut ids: Vec<_> = chats.into_iter().map(|chat| chat.id).collect();
        ids.sort();
        ids
    }

    #[tokio::test]
    async fn requires_an_explicit_choice_and_keeps_other_rooms_live() {
        let _guard = lock(&ENV);
        let (hub, mut notes, _dir) = hub_and_notes("whatsapp-select");
        link(&hub, "matrix-1", Protocol::Matrix, None);
        hub.upsert_chat(room("wa", Some("sh-whatsapp")));
        hub.upsert_chat(room("tg", Some("telegram")));
        hub.upsert_chat(room("other", None));
        hub.account_bridges("matrix-1", vec![BridgeState { network: "whatsapp".into(), connected: true, ..Default::default() }]);
        let account = "matrix-1".to_owned();
        assert_eq!(hub.whatsapp_mode(), WhatsappMode::None);
        assert_eq!(listed(&hub).await, ["other", "tg"]);
        let direct = Request::Login { start: LoginStart::WhatsappQr };
        let portal = Request::SendText { account: account.clone(), chat: "wa".into(), body: "x".into(), reply_to: None };
        let files = Request::SendFiles {
            account: account.clone(),
            chat: "wa".into(),
            selection: confluence_core::ipc::FileSelection {
                local_id: "local-portal".into(), files: Vec::new(), caption: String::new(),
                as_files: false, as_voice: false, reply_to: None,
            },
        };
        for request in [direct.clone(), portal.clone(), files.clone()] {
            assert!(matches!(hub.handle(request).await, Reply::Error { message } if message == INACTIVE));
        }
        let mut events = hub.subscribe();
        let incoming = |chat: &str| Message { account: account.clone(), chat: chat.into(), ..fresh("m", text("search here")) };
        hub.upsert_message(incoming("wa"), true);
        assert!(events.try_recv().is_err());
        assert!(!std::iter::from_fn(|| notes.try_recv().ok()).any(|n| matches!(n, Note::Message { .. })));
        hub.upsert_message(incoming("other"), true);
        let request = Request::SearchMessages {
            account: account.clone(),
            chat: None,
            query: "search".into(),
            before: None,
            before_id: None,
            limit: 1,
        };
        let Reply::Messages { messages, more } = hub.handle(request).await else { panic!() };
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].chat, "other");
        assert!(!more);
        set(&hub, choose("matrix")).await.unwrap();
        assert!(hub.uses_bridge("whatsapp"));
        assert!(hub.check_route(&portal).is_ok() && hub.check_route(&direct).is_err());
        assert!(hub.check_route(&files).is_ok());
        assert_eq!(listed(&hub).await, ["other", "tg", "wa"]);
        assert!(hub.get_message("matrix-1", "wa", "m").is_some());
        set(&hub, choose("arton")).await.unwrap();
        assert!(!hub.uses_bridge("whatsapp") && hub.uses_bridge("telegram"));
        assert!(hub.check_route(&portal).is_err() && hub.check_route(&direct).is_err());
        assert!(hub.check_route(&files).is_err());
        assert_eq!(listed(&hub).await, ["other", "tg"]);
        let removed = told(&mut events, |e| match e {
            Event::ChatRemoved { chat, .. } => Some(chat),
            _ => None,
        });
        assert_eq!(removed, ["wa"]);
        assert!(set(&hub, choose("wrong")).await.is_err());
        assert_eq!(hub.whatsapp_mode(), Arton);
        assert_eq!(hub.settings_file.load().0.accounts.whatsapp, Arton);
        set(&hub, choose("bridge")).await.unwrap();
        assert!(hub.check_route(&direct).is_ok() && hub.check_route(&portal).is_err());
        assert_eq!(hub.account(&account).unwrap().state, AccountState::Online);
    }

    #[tokio::test]
    async fn switching_off_the_direct_connection_keeps_the_link_and_its_history() {
        let _guard = lock(&ENV);
        let (hub, _dir) = hub("whatsapp-direct");
        set(&hub, choose("bridge")).await.unwrap();
        let fake = Arc::new(Fake::default());
        link(&hub, "wa-one", Protocol::Whatsapp, Some(fake.clone()));
        hub.upsert_chat(Chat { account: "wa-one".into(), id: "direct".into(), ..Default::default() });
        assert_eq!(listed(&hub).await, ["direct"]);
        set(&hub, choose("matrix")).await.unwrap();
        assert_eq!(fake.asked(), ["disconnect"]);
        assert_eq!(hub.account("wa-one").unwrap().state, AccountState::Offline);
        assert!(hub.backend("wa-one").is_err());
        assert!(matches!(hub.handle(Request::ReconnectAccount { account: "wa-one".into() }).await, Reply::Error { .. }));
        assert!(hub.takers().is_empty());
        assert!(listed(&hub).await.is_empty());
        assert!(hub.get_chat("wa-one", "direct").is_some());
        assert!(hub.settings().accounts.connect.is_empty());
    }
}
