//! Why something did not work, as the service's codes and a sentence for the
//! user.

use std::time::Duration;

use anyhow::anyhow;
use confluence_core::backend::{Refused, RetryAfter, SendFailed};
use confluence_core::model::{Timestamp, fail};
use whatsapp_rust::{
    AppStateError, BlockingError, ChatStateError, ClientError, ClientUploadError, ContactError, ErrorChainExt,
    GroupError, IqError, MediaReuploadError, MexError, NewsletterError, PdoError, ReceiptError, ScheduledError,
    SendError,
};

use crate::shared::now_ms;
use crate::texts;

/// Wait after a refusal for asking too much that names none.
const PAUSE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Name from `model::fail`.
    pub code: &'static str,
    /// What the user reads. The end of a wait is never part of it.
    pub sentence: String,
    pub retry_at: Option<Timestamp>,
}

impl Failure {
    pub fn new(code: &'static str, sentence: impl Into<String>) -> Self {
        Failure { code, sentence: sentence.into(), retry_at: None }
    }

    /// The network asked for a pause.
    fn wait(pause: Duration, now: Timestamp) -> Self {
        Failure { retry_at: Some(now + pause.as_millis() as i64), ..Failure::new(fail::RATE, texts::RATE) }
    }

    /// Something no other code says, in the words of the network.
    fn other(error: &(impl std::error::Error + ?Sized)) -> Self {
        log::warn!("[whatsapp] an error of no known kind: {error}");
        Failure::new(fail::OTHER, error.to_string())
    }

    /// Of something that has no id of ours, such as a new group: trying again
    /// after a lost answer could make it twice.
    #[allow(dead_code)] // For whatever creates a chat.
    pub fn of_something_new(self) -> Self {
        if self.code == fail::UNCONFIRMED { Failure::new(fail::OTHER, texts::LOOK_FIRST) } else { self }
    }
}

impl From<Failure> for SendFailed {
    fn from(f: Failure) -> Self {
        SendFailed { code: f.code, detail: Some(f.sentence), retry_at: f.retry_at }
    }
}

/// Whether the server says with this that it was asked too much.
fn is_rate(code: u16, backoff: Option<u32>) -> bool {
    code == 429 || backoff.is_some()
}

/// How long to ask nothing more, when that is what an error of the library is
/// about: as long as the server says, or `unnamed` when it does not.
pub fn pause(error: &anyhow::Error, unnamed: Duration) -> Option<Duration> {
    let error: &(dyn std::error::Error + Send + Sync + 'static) = error.as_ref();
    if let Some(r) = error.server_rejection().filter(|r| is_rate(r.code, r.backoff)) {
        return Some(r.backoff.map_or(unnamed, |s| Duration::from_secs(s.into())));
    }
    // The servers of the files answer with a status alone.
    (error.http_status() == Some(429)).then_some(unnamed)
}

/// What a code of the server means, wherever it came in: a refused request or
/// the answer to a message.
pub fn by_code(code: u16, backoff: Option<u32>, detail: &str, now: Timestamp) -> Failure {
    if is_rate(code, backoff) {
        return Failure::wait(backoff.map_or(PAUSE, |s| Duration::from_secs(s.into())), now);
    }
    match code {
        401 | 403 | 420 | 421 => Failure::new(fail::NOT_ALLOWED, texts::NOT_ALLOWED),
        404 | 410 => Failure::new(fail::CHAT_GONE, texts::CHAT_GONE),
        463 => Failure::new(fail::REFUSED_BY_PEER, texts::REFUSED_BY_PEER),
        _ => {
            log::warn!("[whatsapp] refused with code {code}");
            let detail = if detail.is_empty() { "refused" } else { detail };
            Failure::new(fail::OTHER, format!("WhatsApp: {detail} ({code})"))
        }
    }
}

/// Whether the server says with this that the account is not in a group.
pub fn is_outside(e: &GroupError) -> bool {
    e.server_rejection().is_some_and(|r| matches!(r.code, 403 | 404))
}

/// What the answer of the server to a message means.
pub fn answered(code: &str, now: Timestamp) -> SendFailed {
    match code.parse() {
        Ok(code) => by_code(code, None, "", now),
        Err(_) => Failure::new(fail::OTHER, format!("WhatsApp: {code}")),
    }
    .into()
}

fn offline() -> Failure {
    Failure::new(fail::OFFLINE, texts::OFFLINE)
}

fn unconfirmed() -> Failure {
    Failure::new(fail::UNCONFIRMED, texts::UNCONFIRMED)
}

fn encryption() -> Failure {
    Failure::new(fail::ENCRYPTION, texts::ENCRYPTION)
}

fn iq(e: &IqError, now: Timestamp) -> Failure {
    match e {
        IqError::NotConnected | IqError::Socket(_) => offline(),
        IqError::Timeout | IqError::Disconnected(_) | IqError::InternalChannelClosed => unconfirmed(),
        IqError::EncryptSend(_) => encryption(),
        IqError::ServerError { code, text, backoff, .. } => by_code(*code, *backoff, text, now),
        other => by_cause(other, now),
    }
}

fn client(e: &ClientError, now: Timestamp) -> Failure {
    match e {
        ClientError::NotConnected | ClientError::Socket(_) | ClientError::NotLoggedIn => offline(),
        ClientError::StaleConnectionGeneration => unconfirmed(),
        ClientError::EncryptSend(_) => encryption(),
        ClientError::Iq(e) => iq(e, now),
        other => by_cause(other, now),
    }
}

/// For the kinds that say nothing by themselves: whatever is behind them.
fn by_cause(e: &(impl std::error::Error + 'static), now: Timestamp) -> Failure {
    if let Some(r) = e.server_rejection() {
        return by_code(r.code, r.backoff, r.text, now);
    }
    if e.is_timeout() {
        return unconfirmed();
    }
    if e.is_transport_unavailable() {
        return offline();
    }
    Failure::other(e)
}

fn send(e: &SendError, now: Timestamp) -> Failure {
    match e {
        SendError::Client(e) => client(e, now),
        SendError::NotLoggedIn => offline(),
        SendError::Iq(e) => iq(e, now),
        SendError::NoRecipientDevice(_)
        | SendError::PrimaryDeviceRejected(_)
        | SendError::RequiredSenderKeyDistribution(_)
        | SendError::SignalMaintenance(_) => encryption(),
        SendError::RecipientNoLid(_) => Failure::new(fail::CHAT_GONE, texts::NOT_ON_WHATSAPP),
        SendError::InvalidRequest(why) => Failure::new(fail::OTHER, why.clone()),
        other => by_cause(other, now),
    }
}

fn upload(e: &ClientUploadError) -> Failure {
    match (e, e.http_status()) {
        (ClientUploadError::Session(IqError::NotConnected | IqError::Socket(_)), _) => offline(),
        (_, Some(413)) => Failure::new(fail::TOO_LARGE, texts::TOO_LARGE),
        _ => Failure::new(fail::UPLOAD, texts::UPLOAD),
    }
}

impl From<SendError> for Failure {
    fn from(e: SendError) -> Self {
        send(&e, now_ms())
    }
}

impl From<ClientError> for Failure {
    fn from(e: ClientError) -> Self {
        client(&e, now_ms())
    }
}

impl From<IqError> for Failure {
    fn from(e: IqError) -> Self {
        iq(&e, now_ms())
    }
}

impl From<ClientUploadError> for Failure {
    fn from(e: ClientUploadError) -> Self {
        upload(&e)
    }
}

impl From<MexError> for Failure {
    fn from(e: MexError) -> Self {
        match e {
            MexError::Request(e) => e.into(),
            // These requests number their errors like the rest.
            MexError::GraphQl { code, message, .. } => match u16::try_from(code) {
                Ok(code) => by_code(code, None, &message, now_ms()),
                Err(_) => Failure::new(fail::OTHER, message),
            },
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<GroupError> for Failure {
    fn from(e: GroupError) -> Self {
        match e {
            GroupError::Iq(e) => e.into(),
            GroupError::Mex(e) => e.into(),
            GroupError::InvalidRequest(why) => Failure::new(fail::OTHER, why),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<NewsletterError> for Failure {
    fn from(e: NewsletterError) -> Self {
        match e {
            NewsletterError::Send(e) => e.into(),
            NewsletterError::Mex(e) => e.into(),
            NewsletterError::Iq(e) => e.into(),
            NewsletterError::Client(e) => e.into(),
            NewsletterError::NotFound(_) => Failure::new(fail::CHAT_GONE, texts::CHAT_GONE),
            NewsletterError::InvalidRequest(why) => Failure::new(fail::OTHER, why),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<BlockingError> for Failure {
    fn from(e: BlockingError) -> Self {
        match e {
            BlockingError::Iq(e) => e.into(),
            // Modern WhatsApp blocks by an address it did not find.
            BlockingError::InvalidJid(_) => Failure::new(fail::CHAT_GONE, texts::NOT_ON_WHATSAPP),
            BlockingError::Stale => unconfirmed(),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<ContactError> for Failure {
    fn from(e: ContactError) -> Self {
        match e {
            ContactError::Iq(e) => e.into(),
            ContactError::InvalidJid(_) => Failure::new(fail::CHAT_GONE, texts::NOT_ON_WHATSAPP),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<AppStateError> for Failure {
    fn from(e: AppStateError) -> Self {
        match e {
            AppStateError::NotConnected => offline(),
            AppStateError::StaleConnection => unconfirmed(),
            AppStateError::InvalidRequest(why) => Failure::new(fail::OTHER, why),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<MediaReuploadError> for Failure {
    fn from(e: MediaReuploadError) -> Self {
        match e {
            MediaReuploadError::Client(e) => client(&e, now_ms()),
            MediaReuploadError::NotLoggedIn | MediaReuploadError::ClientUnavailable => offline(),
            MediaReuploadError::Timeout { .. } | MediaReuploadError::Cancelled { .. } => unconfirmed(),
            MediaReuploadError::Rejected { code: Some(code), .. } => by_code(code, None, "", now_ms()),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<ReceiptError> for Failure {
    fn from(e: ReceiptError) -> Self {
        match e {
            ReceiptError::Read(e) | ReceiptError::Played(e) => e.into(),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<ChatStateError> for Failure {
    fn from(e: ChatStateError) -> Self {
        match e {
            ChatStateError::Client(e) => e.into(),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<PdoError> for Failure {
    fn from(e: PdoError) -> Self {
        match e {
            PdoError::Client(e) => e.into(),
            PdoError::Send(e) => e.into(),
            other => by_cause(&other, now_ms()),
        }
    }
}

impl From<ScheduledError> for Failure {
    fn from(e: ScheduledError) -> Self {
        match e {
            ScheduledError::Send(e) => e.into(),
            ScheduledError::AccountChanged => offline(),
            ScheduledError::UnsupportedMessage | ScheduledError::MediaDisabled => {
                Failure::new(fail::KIND_NOT_ALLOWED, e.to_string())
            }
            ScheduledError::UnsupportedChat | ScheduledError::Disabled => Failure::new(fail::NOT_ALLOWED, e.to_string()),
            other => Failure::new(fail::OTHER, other.to_string()),
        }
    }
}

/// Why a message did not go out.
pub fn send_failed(e: &SendError, now: Timestamp) -> SendFailed {
    send(e, now).into()
}

/// The answer of anything but a send, marked for the service when it is a
/// pause or when asking again cannot help.
pub fn refused(why: impl Into<Failure>) -> anyhow::Error {
    let why = why.into();
    match why.code {
        fail::RATE => {
            let left = why.retry_at.unwrap_or_default() - now_ms();
            RetryAfter(Duration::from_secs(left.max(1).unsigned_abs().div_ceil(1000))).into()
        }
        // The next try may well work.
        fail::OFFLINE | fail::UNCONFIRMED | fail::ENCRYPTION | fail::UPLOAD => anyhow!(why.sentence),
        // The usual sentence of this one is about writing.
        fail::NOT_ALLOWED if why.sentence == texts::NOT_ALLOWED => Refused(texts::REFUSED.into()).into(),
        _ => Refused(why.sentence).into(),
    }
}

/// Whether the network was asked too much, or limits the account: nothing like
/// it is to be tried soon.
pub fn is_limit(error: &anyhow::Error) -> bool {
    let limits = |f: &SendFailed| matches!(f.code, fail::RATE | fail::ACCOUNT);
    error.downcast_ref::<RetryAfter>().is_some() || error.downcast_ref::<SendFailed>().is_some_and(limits)
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use whatsapp_rust::http::HttpStatusError;
    use whatsapp_rust::wacore_binary::{Node, OwnedNodeRef, builder::NodeBuilder, marshal::marshal};
    use whatsapp_rust::{MediaReuploadPhase, RejectionStanza};

    use super::*;

    const NOW: Timestamp = 1_700_000_000_000;

    fn stanza() -> RejectionStanza {
        let node: Node = NodeBuilder::new("iq").build();
        // The first byte is the format, which is not part of the node.
        Arc::new(OwnedNodeRef::new(marshal(&node).unwrap()[1..].to_vec()).unwrap()).into()
    }

    pub fn server(code: u16, backoff: Option<u32>) -> IqError {
        IqError::ServerError { code, text: "said so".into(), error_type: None, backoff, response: stanza() }
    }

    fn told(e: SendError) -> (&'static str, String, Option<Timestamp>) {
        let failed = send_failed(&e, NOW);
        (failed.code, failed.detail.unwrap(), failed.retry_at)
    }

    fn code(e: SendError) -> &'static str {
        told(e).0
    }

    #[test]
    fn what_did_not_leave_is_offline_and_what_got_lost_is_unconfirmed() {
        assert_eq!(code(SendError::Client(ClientError::NotConnected)), fail::OFFLINE);
        assert_eq!(code(SendError::NotLoggedIn), fail::OFFLINE);
        assert_eq!(code(ClientError::Iq(IqError::NotConnected).into()), fail::OFFLINE);
        for lost in [
            SendError::Iq(IqError::Timeout),
            SendError::Iq(IqError::Disconnected(Box::new(NodeBuilder::new("disconnect").build()))),
            SendError::Iq(IqError::InternalChannelClosed),
            SendError::Client(ClientError::StaleConnectionGeneration),
        ] {
            assert_eq!(code(lost), fail::UNCONFIRMED);
        }
    }

    #[test]
    fn keys_that_are_missing_are_encryption() {
        let store = whatsapp_rust::SignalMaintenanceError::CorruptKey("x".into());
        assert_eq!(code(SendError::SignalMaintenance(store)), fail::ENCRYPTION);
    }

    #[test]
    fn someone_without_whatsapp_is_told_so() {
        let (code, sentence, _) = told(SendError::RecipientNoLid("34600111222@s.whatsapp.net".parse().unwrap()));
        assert_eq!((code, sentence.as_str()), (fail::CHAT_GONE, "This number is not on WhatsApp"));
    }

    #[test]
    fn codes_of_the_server_have_their_reason() {
        let rows: [(&[u16], &str); 4] = [
            (&[401, 403, 420, 421], fail::NOT_ALLOWED),
            (&[404, 410], fail::CHAT_GONE),
            (&[463], fail::REFUSED_BY_PEER),
            (&[400, 406, 415, 479], fail::OTHER),
        ];
        for (codes, want) in rows {
            for n in codes {
                assert_eq!(code(SendError::Iq(server(*n, None))), want, "{n}");
                // The same number says the same wherever it comes from.
                assert_eq!(by_code(*n, None, "", NOW).code, want, "{n}");
            }
        }
        assert_eq!(code(SendError::InvalidRequest("no text".into())), fail::OTHER);
        assert_eq!(told(SendError::InvalidRequest("no text".into())).1, "no text");
        // Behind something else it is still found.
        assert_eq!(code(SendError::Internal(Box::new(server(403, None)))), fail::NOT_ALLOWED);
    }

    #[test]
    fn a_pause_says_when_it_ends_in_its_field_only() {
        for (e, seconds) in [(server(429, None), 60), (server(429, Some(30)), 30), (server(503, Some(5)), 5)] {
            let (code, sentence, at) = told(SendError::Iq(e));
            assert_eq!((code, at), (fail::RATE, Some(NOW + seconds * 1000)));
            assert_eq!(sentence, texts::RATE);
        }
    }

    #[test]
    fn a_pause_is_found_behind_any_error() {
        let unnamed = Duration::from_secs(300);
        let of = |e: anyhow::Error| pause(&e, unnamed);
        assert_eq!(of(GroupError::Iq(server(429, Some(30))).into()), Some(Duration::from_secs(30)));
        assert_eq!(of(GroupError::Iq(server(429, None)).into()), Some(unnamed));
        assert_eq!(of(AppStateError::Internal(Box::new(server(503, Some(5)))).into()), Some(Duration::from_secs(5)));
        assert_eq!(of(anyhow::Error::from(HttpStatusError { status: 429 }).context("a picture")), Some(unnamed));
        for other in [
            GroupError::Iq(server(403, None)).into(),
            GroupError::Iq(IqError::Timeout).into(),
            HttpStatusError { status: 404 }.into(),
            anyhow!("not a group"),
        ] {
            assert_eq!(of(other), None);
        }
    }

    #[test]
    fn an_unknown_code_is_other_and_names_it() {
        let (code, sentence, at) = told(SendError::Iq(server(499, None)));
        assert_eq!((code, at), (fail::OTHER, None));
        assert!(sentence.contains("499") && sentence.contains("said so"), "{sentence}");
    }

    #[test]
    fn the_answer_to_a_message_is_a_code() {
        assert_eq!(answered("403", NOW).code, fail::NOT_ALLOWED);
        assert_eq!((answered("429", NOW).code, answered("429", NOW).retry_at), (fail::RATE, Some(NOW + 60_000)));
        assert_eq!(answered("what", NOW).detail.as_deref(), Some("WhatsApp: what"));
    }

    #[test]
    fn uploads_are_told_apart_by_their_size() {
        let refused = |status| ClientUploadError::Status { context: "upload".into(), status: HttpStatusError { status } };
        assert_eq!(upload(&refused(413)).code, fail::TOO_LARGE);
        assert_eq!(upload(&refused(500)).code, fail::UPLOAD);
        assert_eq!(upload(&ClientUploadError::NoHosts).code, fail::UPLOAD);
        assert_eq!(upload(&ClientUploadError::Session(IqError::NotConnected)).code, fail::OFFLINE);
    }

    #[test]
    fn every_error_of_the_library_has_a_code() {
        let code = |f: Failure| f.code;
        assert_eq!(code(GroupError::Iq(server(403, None)).into()), fail::NOT_ALLOWED);
        assert_eq!(code(GroupError::InvalidRequest("x".into()).into()), fail::OTHER);
        assert_eq!(code(NewsletterError::NotFound("1@newsletter".parse().unwrap()).into()), fail::CHAT_GONE);
        assert_eq!(code(NewsletterError::Client(ClientError::NotConnected).into()), fail::OFFLINE);
        assert_eq!(code(BlockingError::InvalidJid("x".into()).into()), fail::CHAT_GONE);
        assert_eq!(code(BlockingError::Iq(server(429, None)).into()), fail::RATE);
        assert_eq!(code(AppStateError::NotConnected.into()), fail::OFFLINE);
        assert_eq!(code(AppStateError::StaleConnection.into()), fail::UNCONFIRMED);
        assert_eq!(code(AppStateError::Internal(Box::new(IqError::Timeout)).into()), fail::UNCONFIRMED);
        let lost = MediaReuploadError::Timeout { phase: MediaReuploadPhase::Notification };
        assert_eq!(code(lost.into()), fail::UNCONFIRMED);
        let gone = MediaReuploadError::Rejected { code: Some(404), response: stanza() };
        assert_eq!(code(gone.into()), fail::CHAT_GONE);
        assert_eq!(code(ReceiptError::Played(ClientError::NotConnected).into()), fail::OFFLINE);
        assert_eq!(code(ChatStateError::Client(ClientError::StaleConnectionGeneration).into()), fail::UNCONFIRMED);
        assert_eq!(code(PdoError::Send(SendError::NotLoggedIn).into()), fail::OFFLINE);
        assert_eq!(code(ScheduledError::Disabled.into()), fail::NOT_ALLOWED);
        assert_eq!(code(ScheduledError::Send(SendError::NotLoggedIn).into()), fail::OFFLINE);
    }

    #[test]
    fn a_lost_answer_about_something_new_asks_to_look_first() {
        let lost = Failure::from(GroupError::Iq(IqError::Timeout)).of_something_new();
        assert_eq!(lost, Failure::new(fail::OTHER, "It could not be confirmed. Look at your chats before trying again"));
        assert_eq!(Failure::from(IqError::NotConnected).of_something_new().code, fail::OFFLINE);
    }

    #[test]
    fn other_calls_answer_a_pause_or_a_refusal() {
        let pause = refused(server(429, Some(30)));
        assert_eq!(pause.downcast_ref::<RetryAfter>(), Some(&RetryAfter(Duration::from_secs(30))));
        let no = refused(server(403, None));
        assert_eq!(no.downcast_ref::<Refused>().unwrap().0, "The network refused it");
        // A lost connection is neither: the next try may work.
        let lost = refused(IqError::NotConnected);
        assert!(lost.downcast_ref::<Refused>().is_none() && lost.downcast_ref::<RetryAfter>().is_none());
        assert_eq!(lost.to_string(), "WhatsApp is offline");
    }
}
