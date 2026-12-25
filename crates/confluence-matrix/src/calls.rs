//! The calls of a chat: the entry that each has in it, what the events after
//! it tell of how it went, and declining one. None is made or taken here.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use confluence_core::backend::{Pressed, Refused};
use confluence_core::model::{Button, Content, Message, ServiceLine, Timestamp};
use matrix_sdk::Room;
use serde_json::{Value, json};

use crate::backend::{Session, event_id};
use crate::links::Call;
use crate::mapping::{Mapped, RoomContext, text};
use crate::sync::{json as event_json, now};
use crate::{errors, say};

/// The events that a call starts with: one of two people, and the news of one
/// that goes on in the room.
pub const STARTS: &[&str] = &["m.call.invite", "m.rtc.notification", "org.matrix.msc4075.rtc.notification"];
/// State events of those who take part in a call of the room.
const MEMBER: &[&str] = &["org.matrix.msc3401.call.member", "m.rtc.member", "org.matrix.msc4143.rtc.member"];
/// Name of the button that declines a call.
const DECLINE: &str = "decline";
/// How far the clock of the sender may be from the one of the server.
const CLOCKS: u64 = 20_000;
/// Longest time that one is taken to ring, whatever its event says.
const LONGEST_RING: Timestamp = 5 * 60 * 1000;
/// A call is news this long.
pub const NEWS: Timestamp = 30_000;

/// The call that an entry of a chat is of.
#[derive(Debug, Clone, PartialEq)]
pub struct Ring {
    pub call: String,
    /// Until when it can be declined, 0 when it cannot.
    pub until: Timestamp,
}

/// What became of a call.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub call: String,
    pub ts: Timestamp,
    pub what: What,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum What {
    /// The other side took it.
    Answered,
    /// The account did, on another device.
    Elsewhere,
    Declined,
    Ended(&'static str),
}

pub fn is_video(content: &Value) -> bool {
    let offered = content.pointer("/offer/sdp").and_then(Value::as_str);
    offered.is_some_and(|sdp| sdp.lines().any(|line| line.starts_with("m=video")))
        || text(content, "m.call.intent") == Some("video")
}

/// The entry of a call of which nothing else is known.
pub fn entry(video: bool) -> Content {
    Content::Call { video, missed: false, duration_ms: None, result: None }
}

/// The call that an event starts, and whether it is for the account to decline.
pub fn ring(ctx: &RoomContext, kind: &str, id: &str, sender: &str, content: &Value, ts: Timestamp) -> Option<Ring> {
    if !STARTS.contains(&kind) {
        return None;
    }
    let length = content.get("lifetime").and_then(Value::as_i64).unwrap_or(0).clamp(0, LONGEST_RING);
    let own = kind == "m.call.invite";
    let (call, from, meant) = if own {
        let invited = text(content, "invitee");
        (text(content, "call_id")?, ts, invited.is_none_or(|user| user == ctx.me))
    } else {
        let named = content.pointer("/m.mentions/user_ids").and_then(Value::as_array);
        let room = content.pointer("/m.mentions/room").and_then(Value::as_bool) == Some(true);
        let meant = room || named.is_none_or(|users| users.is_empty() || users.iter().any(|user| user == ctx.me));
        let sent = content.get("sender_ts").and_then(Value::as_i64).filter(|sent| sent.abs_diff(ts) <= CLOCKS);
        (id, sent.unwrap_or(ts), meant)
    };
    // Nobody but the network itself can decline a call of a bridged chat.
    let mine = sender != ctx.me && meant && !ctx.bridged;
    let until = if mine { from.saturating_add(length) } else { 0 };
    Some(Ring { call: call.to_string(), until })
}

/// What an event after the first one tells of a call.
pub fn step(ctx: &RoomContext, kind: &str, sender: &str, content: &Value, ts: Timestamp) -> Option<Step> {
    let what = match kind {
        "m.call.answer" if sender == ctx.me => What::Elsewhere,
        "m.call.answer" => What::Answered,
        "m.call.reject" => What::Declined,
        "m.call.hangup" => What::Ended(match text(content, "reason") {
            Some("invite_timeout") => "missed",
            Some("user_busy") => "busy",
            Some("ice_failed" | "ice_timeout" | "user_media_failed" | "unknown_error") => "failed",
            // Older programs give none.
            _ => "hangup",
        }),
        // One of many who does not join does not end the call for the others.
        "m.rtc.decline" | "org.matrix.msc4310.rtc.decline" if sender == ctx.me || ctx.direct => What::Declined,
        _ => return None,
    };
    let call = match kind {
        "m.rtc.decline" | "org.matrix.msc4310.rtc.decline" => {
            content.pointer("/m.relates_to/event_id").and_then(Value::as_str)
        }
        _ => text(content, "call_id"),
    };
    Some(Step { call: call?.to_string(), ts, what })
}

impl Call {
    /// Adds what an event tells. They may come in any order.
    pub fn take(&mut self, step: &Step) {
        let result = match step.what {
            What::Answered => {
                self.answered = Some(step.ts);
                return;
            }
            What::Elsewhere => {
                self.answered = Some(step.ts);
                "elsewhere"
            }
            What::Declined => "declined",
            What::Ended(result) => {
                self.ended = Some(step.ts);
                result
            }
        };
        self.until = 0;
        // How a call ended says less than who took it or did not want it.
        if self.result.is_none() || !matches!(step.what, What::Ended(_)) {
            self.result = Some(result.to_string());
        }
    }

    /// Puts what is known of the call into its entry.
    pub fn show(&self, message: &mut Message) {
        if let Content::Call { missed, duration_ms, result, .. } = &mut message.content {
            *missed = self.result.as_deref() == Some("missed");
            *result = self.result.clone();
            let lasted = self.answered.zip(self.ended).map(|(from, to)| to.saturating_sub(from));
            *duration_ms = lasted.and_then(|lasted| u64::try_from(lasted).ok());
        }
        message.buttons.clear();
        if self.until > 0 {
            let button = Button {
                id: DECLINE.into(),
                label: say::DECLINE.into(),
                kind: "callback".into(),
                ..Default::default()
            };
            message.buttons.push(vec![button]);
        }
    }
}

/// Whoever comes into the call of a room with this event, which is nobody when
/// they were in it already or go.
pub fn joins(event: &Value) -> Option<&str> {
    text(event, "type").filter(|kind| MEMBER.contains(kind) && event.get("state_key").is_some())?;
    let present = |content: Option<&Value>| {
        let content = content.and_then(Value::as_object).filter(|content| !content.is_empty())?;
        // The older form has a list of the devices.
        Some(content.get("memberships").is_none_or(|list| list.as_array().is_some_and(|list| !list.is_empty())))
    };
    let present = |content| present(content).unwrap_or(false);
    let joined = present(event.get("content")) && !present(event.pointer("/unsigned/prev_content"));
    text(event, "sender").filter(|_| joined)
}

/// The line for a call that has started in a room.
pub fn started(ctx: &RoomContext, event: &Value) -> Mapped {
    let sender = text(event, "sender").unwrap_or_default();
    let line = ServiceLine {
        kind: "call_started".into(),
        actor: Some(sender.to_string()),
        actor_name: Some(ctx.name(sender)),
        text: say::CALL_STARTED.into(),
        ..Default::default()
    };
    let (Some(id), Some(ts)) = (text(event, "event_id"), event.get("origin_server_ts").and_then(Value::as_i64)) else {
        return Mapped::Ignored;
    };
    crate::mapping::message(ctx, event, id, sender, ts, Content::Service(line), None)
}

impl Session {
    /// Takes the button off a call once its time is over.
    pub fn watch_ring(self: &Arc<Self>, chat: String, call: String, until: Timestamp) {
        let session = self.clone();
        self.spawn(async move {
            let left = u64::try_from(until - now()).unwrap_or(0);
            tokio::time::sleep(Duration::from_millis(left)).await;
            let mut batch = session.batch(&chat);
            batch.ring_over(&call);
            batch.finish(false);
        });
    }

    /// The same for those that rang when the program was last closed.
    pub fn watch_rings(self: &Arc<Self>) {
        for (chat, call, until) in self.links.open_calls() {
            self.watch_ring(chat, call, until);
        }
    }

    /// Presses the button of a message. Only calls have one.
    pub async fn press(self: &Arc<Self>, chat: &str, message: &str, button: &str) -> Result<Pressed> {
        let over = || Refused(say::CALL_OVER.into());
        let call = self.links.call_of(chat, message).filter(|_| button == DECLINE).ok_or_else(over)?;
        if self.links.call(chat, &call).until <= now() {
            return Err(over().into());
        }
        let room = self.room(chat)?;
        if call == message {
            let declined = room.make_decline_call_event(&event_id(message)?).await;
            let declined = declined.map_err(|e| anyhow!(e)).context(say::REFUSED)?;
            room.send(declined).await.map_err(errors::refused).context(say::REFUSED)?;
        } else {
            let (kind, content) = self.refusal_of(&room, message, &call).await?;
            room.send_raw(kind, content).await.map_err(errors::refused).context(say::REFUSED)?;
        }
        let mut batch = self.batch(chat);
        batch.apply(Mapped::Call(Step { call, ts: now(), what: What::Declined }), None, false);
        self.settle(&room, batch, false);
        Ok(Pressed::default())
    }

    /// The event that declines a call of two people. The first version of these
    /// calls has none of its own for it: there the call is hung up.
    async fn refusal_of(&self, room: &Room, message: &str, call: &str) -> Result<(&'static str, Value)> {
        let event = room.load_or_fetch_event(&event_id(message)?, None).await;
        let event = event_json(&event.map_err(errors::refused).context(say::NOT_FOUND)?);
        let version = event.pointer("/content/version").cloned().unwrap_or_else(|| json!("1"));
        if version == json!(0) || version == json!("0") {
            return Ok(("m.call.hangup", json!({"call_id": call, "version": version})));
        }
        let party = self.client.device_id().map(ToString::to_string).unwrap_or_default();
        Ok(("m.call.reject", json!({"call_id": call, "party_id": party, "version": version})))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::links::Links;
    use crate::mapping::map_event;
    use crate::timeline::Batch;
    use crate::timeline::tests::FakeHost;
    use confluence_core::backend::Host;

    const ME: &str = "@me:x";
    const ANA: &str = "@ana:x";

    fn event(id: &str, kind: &str, sender: &str, ts: Timestamp, content: Value) -> Value {
        json!({"type": kind, "event_id": id, "sender": sender, "origin_server_ts": ts, "content": content})
    }

    fn invite(ts: Timestamp, sdp: &str) -> Value {
        let offer = json!({"type": "offer", "sdp": sdp});
        let content = json!({"call_id": "c1", "party_id": "p", "version": "1", "lifetime": 60_000, "offer": offer});
        event("$call", "m.call.invite", ANA, ts, content)
    }

    fn told(kind: &str, sender: &str, ts: Timestamp, reason: Option<&str>) -> Value {
        let mut content = json!({"call_id": "c1", "party_id": "q", "version": "1"});
        if let Some(reason) = reason {
            content["reason"] = reason.into();
        }
        event(&format!("$later{ts}"), kind, sender, ts, content)
    }

    fn map(event: &Value, bridged: bool) -> Mapped {
        let names = HashMap::new();
        let ctx = RoomContext { account: "a", chat: "!r", me: ME, direct: true, bot: None, bridged, names: &names };
        map_event(&ctx, event, None)
    }

    /// The entry after some events, and whether it can be declined.
    fn entry_after(events: &[Value], bridged: bool) -> (Content, bool) {
        let (host, links) = (FakeHost::default(), Links::in_memory());
        for event in events {
            let mut batch = Batch::new(&host, &links, "a", "!r", ME);
            batch.apply(map(event, bridged), None, true);
            batch.finish(false);
        }
        assert_eq!(host.messages.lock().unwrap().len(), 1);
        let message = host.get_message("a", "!r", "$call").unwrap();
        (message.content, !message.buttons.is_empty())
    }

    fn ended(result: Option<&str>, duration: Option<u64>) -> Content {
        let missed = result == Some("missed");
        Content::Call { video: false, missed, duration_ms: duration, result: result.map(str::to_string) }
    }

    #[test]
    fn later_events_complete_the_entry_of_a_call() {
        let start = now() - 5000;
        assert_eq!(entry_after(&[invite(start, "v=0\r\nm=audio 9")], false), (ended(None, None), true));
        let (video, _) = entry_after(&[invite(start, "v=0\r\nm=audio 9\r\nm=video 9")], false);
        assert_eq!(video, entry(true));
        let results = [
            ("invite_timeout", "missed"),
            ("user_busy", "busy"),
            ("user_hangup", "hangup"),
            ("ice_failed", "failed"),
            ("ice_timeout", "failed"),
            ("user_media_failed", "failed"),
            ("unknown_error", "failed"),
        ];
        for (reason, result) in results {
            let events = [invite(start, ""), told("m.call.hangup", ANA, start + 1, Some(reason))];
            assert_eq!(entry_after(&events, false), (ended(Some(result), None), false), "{reason}");
        }
        let declined = [invite(start, ""), told("m.call.reject", ME, start + 1, None)];
        assert_eq!(entry_after(&declined, false), (ended(Some("declined"), None), false));
        // What goes between the two programs is nothing to tell.
        for kind in ["m.call.candidates", "m.call.negotiate", "m.call.select_answer"] {
            assert_eq!(map(&told(kind, ANA, start, None), false), Mapped::Ignored, "{kind}");
        }
    }

    #[test]
    fn the_events_of_a_call_may_come_in_any_order() {
        let start = now() - 9000;
        let events = [
            invite(start, ""),
            told("m.call.answer", ME, start + 1000, None),
            told("m.call.hangup", ANA, start + 4000, Some("user_hangup")),
        ];
        let expected = (ended(Some("elsewhere"), Some(3000)), false);
        for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [0, 2, 1]] {
            assert_eq!(entry_after(&order.map(|at| events[at].clone()), false), expected, "{order:?}");
        }
        // Read again, it is what it was.
        let again = [events[0].clone(), events[1].clone(), events[2].clone(), events[0].clone()];
        assert_eq!(entry_after(&again, false), expected);
    }

    #[test]
    fn only_a_call_that_still_rings_can_be_declined() {
        let start = now() - 5000;
        assert!(entry_after(&[invite(start, "")], false).1);
        assert!(!entry_after(&[invite(start - 60_000, "")], false).1);
        // The bridge has no way to pass it on.
        assert!(!entry_after(&[invite(start, "")], true).1);
        let mut other = invite(start, "");
        other["content"]["invitee"] = json!("@bob:x");
        assert!(!entry_after(&[other], false).1);
        let mut own = invite(start, "");
        own["sender"] = json!(ME);
        assert!(!entry_after(&[own], false).1);
        // The notice of a bridge is a call with nothing after it.
        let notice = json!({"msgtype": "m.notice", "body": "Incoming call",
            "com.beeper.action_message": {"type": "call", "call_type": "voice"}});
        let notice = event("$call", "m.room.message", ANA, start, notice);
        assert_eq!(entry_after(&[notice], true), (ended(None, None), false));
    }

    #[test]
    fn the_news_of_a_call_of_a_room_is_an_entry() {
        let start = now() - 5000;
        let ring = |kind: &str, mentions: Value| {
            let content = json!({"sender_ts": start, "lifetime": 30_000, "notification_type": "ring",
                "m.mentions": mentions, "m.call.intent": "video",
                "m.relates_to": {"rel_type": "m.reference", "event_id": "$member"}});
            event("$call", kind, ANA, start, content)
        };
        for kind in ["m.rtc.notification", "org.matrix.msc4075.rtc.notification"] {
            assert_eq!(entry_after(&[ring(kind, json!({"room": true}))], false), (entry(true), true));
        }
        // A clock that cannot be right does not count.
        for sent in [i64::MIN, i64::MAX, 0] {
            let mut odd = ring("m.rtc.notification", json!({"room": true}));
            odd["content"]["sender_ts"] = json!(sent);
            assert_eq!(entry_after(&[odd], false), (entry(true), true), "{sent}");
        }
        assert!(!entry_after(&[ring("m.rtc.notification", json!({"user_ids": ["@bob:x"]}))], false).1);
        let decline = json!({"m.relates_to": {"rel_type": "m.reference", "event_id": "$call"}});
        let decline = event("$no", "org.matrix.msc4310.rtc.decline", ME, start + 1, decline);
        let (content, button) = entry_after(&[ring("m.rtc.notification", json!({"room": true})), decline], false);
        assert!(matches!(content, Content::Call { result: Some(result), .. } if result == "declined") && !button);
    }

    #[test]
    fn somebody_who_was_in_the_call_does_not_join_it() {
        let member = |content: Value, before: Option<Value>| {
            let mut event = event("$m", "org.matrix.msc3401.call.member", ANA, 1, content);
            event["state_key"] = json!("_@ana:x_DEV_m.call");
            if let Some(before) = before {
                event["unsigned"] = json!({"prev_content": before});
            }
            event
        };
        let there = json!({"application": "m.call", "call_id": "", "device_id": "DEV"});
        assert_eq!(joins(&member(there.clone(), None)), Some(ANA));
        assert_eq!(joins(&member(there.clone(), Some(json!({})))), Some(ANA));
        assert_eq!(joins(&member(there.clone(), Some(there.clone()))), None);
        assert_eq!(joins(&member(json!({}), Some(there))), None);
        assert_eq!(joins(&member(json!({"memberships": []}), None)), None);
        assert_eq!(joins(&event("$m", "m.room.message", ANA, 1, json!({"body": "x"}))), None);
    }
}
