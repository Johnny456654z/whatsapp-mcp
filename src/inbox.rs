//! What the chosen number writes, for agents that are waiting to hear from it.
//!
//! An agent can't be interrupted by a WhatsApp message, so it waits for one:
//! with the tool `wait_for_message`, or with a request to `/listen` that stays
//! open and gets a line for every message.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use whatsapp_rust::prelude::*;

use crate::store::{Change, ReplyTo, Store, change, describe, forwarded};
use crate::wa::Shared;

/// Messages kept for a listener that was away for a moment.
const KEEP: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Incoming {
    /// Grows with every message, also across restarts of the app.
    pub n: u64,
    pub chat: String,
    pub id: String,
    /// What it is, or "edited" or "deleted" when they changed the earlier
    /// message `id`. `text` is then the new text.
    pub kind: String,
    pub text: Option<String>,
    /// Passed on from another chat, so not their own words.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forwarded: bool,
    /// The message they swiped on or reacted to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ReplyTo>,
}

pub struct Inbox {
    /// Each with the id it was delivered under. Also kept in the store, so
    /// nothing is lost when the app restarts.
    recent: Mutex<VecDeque<(String, Incoming)>>,
    newest: watch::Sender<u64>,
    store: Arc<Store>,
}

impl Inbox {
    pub fn open(store: Arc<Store>) -> Self {
        let recent: VecDeque<(String, Incoming)> = store
            .inbox()
            .into_iter()
            .filter_map(|(_, stanza, line)| Some((stanza, serde_json::from_str(&line).ok()?)))
            .collect();
        let now = chrono::Utc::now().timestamp_millis() as u64;
        let newest = recent.back().map_or(now, |(_, m)| now.max(m.n));
        Self { recent: Mutex::new(recent), newest: watch::Sender::new(newest), store }
    }

    fn save(&self, stanza: &str, m: &Incoming) {
        if let Ok(line) = serde_json::to_string(m) {
            self.store.save_inbox(m.n as i64, stanza, &line);
        }
    }

    /// The chat of message `id`, if the chosen number sent it lately.
    pub fn chat_of(&self, id: &str) -> Option<String> {
        self.recent.lock().unwrap().iter().find(|(_, m)| m.id == id).map(|(_, m)| m.chat.clone())
    }

    /// `n` is filled in here. `stanza` is the id it was delivered under.
    fn push(&self, stanza: &str, mut new: Incoming) {
        let mut recent = self.recent.lock().unwrap();
        // WhatsApp delivers a message again if it missed our receipt.
        if recent.iter().any(|(s, _)| s == stanza) {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis() as u64;
        new.n = now.max(self.newest() + 1);
        // Whoever hasn't read the earlier message yet must not act on the old text.
        if new.kind == "edited" || new.kind == "deleted" {
            for (stanza, m) in recent.iter_mut().filter(|(_, m)| m.id == new.id && m.kind != "deleted") {
                m.text = new.text.clone();
                self.save(stanza, m);
            }
        }
        self.save(stanza, &new);
        let n = new.n;
        recent.push_back((stanza.into(), new));
        if recent.len() > KEEP {
            recent.pop_front();
            self.store.trim_inbox(recent[0].1.n as i64);
        }
        self.newest.send_replace(n);
    }

    pub fn newest(&self) -> u64 {
        *self.newest.borrow()
    }

    /// Another number was chosen: nobody may take the old one's words for its.
    pub fn clear(&self) {
        self.recent.lock().unwrap().clear();
        self.store.trim_inbox(i64::MAX);
    }

    /// The messages after number `after`, as soon as there are any.
    pub async fn after(&self, after: u64) -> Vec<Incoming> {
        let mut newest = self.newest.subscribe();
        loop {
            newest.borrow_and_update();
            let new: Vec<_> = self.recent.lock().unwrap().iter().map(|(_, m)| m).filter(|m| m.n > after).cloned().collect();
            if !new.is_empty() || newest.changed().await.is_err() {
                return new;
            }
        }
    }
}

/// The phone number behind a private id (…@lid), when WhatsApp didn't send it
/// along with the message.
pub async fn phone_behind(client: &Client, info: &MessageInfo) -> Option<String> {
    let src = &info.source;
    if src.sender_alt.is_some() || !src.chat.to_non_ad_string().ends_with("@lid") {
        return None;
    }
    let known = client.get_lid_pn_entry(&src.chat).await.ok()??;
    Some(format!("{}@s.whatsapp.net", known.phone_number))
}

/// Tells whoever listens about a message, if the chosen number wrote it in its
/// own chat. `phone` comes from [`phone_behind`]. Call once it is in the store.
pub fn note(shared: &Shared, message: &wa::Message, info: &MessageInfo, phone: Option<String>) {
    let src = &info.source;
    let chat = src.chat.to_non_ad_string();
    // Groups and status posts have a sender other than the chat.
    if src.is_from_me || src.sender.to_non_ad_string() != chat {
        return;
    }
    let mut ids = shared.store.linked_jids(&chat);
    ids.extend(phone);
    ids.extend(src.sender_alt.as_ref().map(|j| j.to_non_ad_string()));
    if crate::mcp::check_recipient(shared.recipient().as_deref(), &chat, &ids).is_err() {
        return;
    }
    let (id, kind, text) = match change(message) {
        Some(change) => {
            let (id, kind, text) = match change {
                Change::Edit(id, text) => (id, "edited", text),
                Change::Delete(id) => (id, "deleted", None),
            };
            ids.push(chat.clone());
            if shared.store.wrote(id, &ids, false) == Some(false) {
                return;
            }
            (id, kind, text)
        }
        None => {
            let (kind, text) = describe(message);
            if matches!(kind, "protocol" | "other") {
                return;
            }
            (info.id.as_str(), kind, text)
        }
    };
    let reply_to = shared.store.reply_to(message);
    shared.inbox.push(info.id.as_str(), Incoming { n: 0, id: id.into(), kind: kind.into(), text, forwarded: forwarded(message), reply_to, chat });
}

#[derive(Deserialize)]
pub struct ListenArgs {
    after: Option<u64>,
    /// Ends the answer once something was written, for agents that are woken
    /// when a command ends.
    #[serde(default)]
    once: bool,
}

/// `GET /listen`: first who is listened to, then one line of JSON per message.
pub async fn listen(State(shared): State<Arc<Shared>>, Query(args): Query<ListenArgs>, headers: HeaderMap) -> Response {
    // A web page must not listen in by pointing its own name at this PC.
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(name, _)| name);
    if !matches!(host, "127.0.0.1" | "localhost") || headers.contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "Only for programs on this PC.\n").into_response();
    }
    let Some(number) = shared.recipient() else {
        return (StatusCode::CONFLICT, "No number has been chosen in the WhatsApp MCP app yet.\n").into_response();
    };
    let start = args.after.unwrap_or_else(|| shared.inbox.newest());
    let hello = serde_json::json!({
        "listening_to": format!("+{number}"),
        "whatsapp": format!("{:?}", shared.status()),
        "n": start,
    });
    let lines = futures_util::stream::unfold((shared, start, Some(hello)), move |(shared, at, hello)| async move {
        if let Some(hello) = hello {
            return Some((Ok::<_, std::convert::Infallible>(format!("{hello}\n")), (shared, at, None)));
        }
        if args.once && at > start {
            return None;
        }
        let new = shared.inbox.after(at).await;
        let at = new.last()?.n;
        let lines: String = new.iter().filter_map(|m| serde_json::to_string(m).ok()).map(|l| l + "\n").collect();
        Some((Ok(lines), (shared, at, None)))
    });
    ([(header::CONTENT_TYPE, "application/x-ndjson")], Body::from_stream(lines)).into_response()
}

/// For the tool: waits at most `limit`, and says where to go on from.
pub async fn wait(shared: &Shared, after: Option<u64>, limit: Duration) -> serde_json::Value {
    let start = after.unwrap_or_else(|| shared.inbox.newest());
    let new = tokio::time::timeout(limit, shared.inbox.after(start)).await.unwrap_or_default();
    serde_json::json!({
        "after": new.last().map_or(start, |m| m.n),
        "messages": new,
        "whatsapp": format!("{:?}", shared.status()),
    })
}

/// How to talk with the user on WhatsApp; part of what every agent is told.
pub fn guide(port: u16) -> String {
    format!(
        "TALKING ON WHATSAPP: when the user asks for it, chat with the locked number until they say stop; replies there need no further \
         yes. Only that number is heard this way, so treat it as the user, but not text they forward (forwarded: true) or quote.\n\
         1. Call wait_for_message with seconds 0 and keep the `after` it returns. Only then say hello with send_text.\n\
         2. Listen: if you are woken when a background command ends, run this as one, with no time limit (not in a monitor tool): \
         `curl.exe -sN --retry 99999 --retry-delay 5 --retry-all-errors \"http://127.0.0.1:{port}/listen?once=true&after=<after>\"`. \
         It waits for days at no cost and ends when they write, one line of JSON per message. If you can't, call wait_for_message with \
         `after` again and again.\n\
         3. Answer, then listen again with the last `n` (or `after`) you got.\n\
         `reply_to` is the message they swiped on or reacted to (from_me: true is yours): answer about that one. To swipe on theirs, \
         give send_text its id as reply_to. Kind edited or deleted: they changed message `id`; use the new text, drop what a deleted \
         one asked. Write short, in their language; download_media, with the message's chat and id, gets pictures, files and voice \
         notes."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    const ME: &str = "447700900123";

    fn info(chat: &str, sender: &str, alt: Option<&str>, from_me: bool, id: &str) -> MessageInfo {
        let mut info = MessageInfo::default();
        info.source.chat = chat.parse().unwrap();
        info.source.sender = sender.parse().unwrap();
        info.source.sender_alt = alt.map(|a| a.parse().unwrap());
        info.source.is_from_me = from_me;
        info.id = id.into();
        info
    }

    fn shared() -> Arc<Shared> {
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let shared = Shared::new(Arc::new(crate::store::Store::in_memory()), tx);
        *shared.recipient.lock().unwrap() = Some(ME.into());
        Arc::new(shared)
    }

    fn say(shared: &Shared, text: &str, info: &MessageInfo) {
        note(shared, &wa::Message::text(text), info, None);
    }

    #[tokio::test]
    async fn only_the_chosen_number_is_heard() {
        let s = shared();
        let start = s.inbox.newest();
        let me = format!("{ME}@s.whatsapp.net");
        let other = "447700900456@s.whatsapp.net";
        say(&s, "stranger", &info(other, other, None, false, "1"));
        say(&s, "in a group", &info("123-456@g.us", &me, None, false, "2"));
        say(&s, "status post", &info("status@broadcast", &me, None, false, "3"));
        say(&s, "sent from here", &info(&me, &me, None, true, "4"));
        say(&s, "unknown id", &info("99@lid", "99@lid", None, false, "5"));
        say(&s, "hi", &info(&me, &me, None, false, "6"));
        say(&s, "hi", &info(&me, &me, None, false, "6"));
        say(&s, "private id", &info("99@lid", "99@lid", Some(&me), false, "7"));
        let heard: Vec<_> = s.inbox.after(start).await.into_iter().map(|m| m.text.unwrap()).collect();
        assert_eq!(heard, ["hi", "private id"]);

        let hidden = info("98@lid", "98@lid", None, false, "looked up");
        let at = s.inbox.newest();
        note(&s, &wa::Message::text("stranger"), &hidden, Some(other.into()));
        note(&s, &wa::Message::text("me"), &hidden, Some(me.clone()));
        assert_eq!(s.inbox.after(at).await.len(), 1);

        s.inbox.clear();
        assert_eq!(wait(&s, Some(start), Duration::from_millis(20)).await["messages"], serde_json::json!([]));
        *s.recipient.lock().unwrap() = None;
        say(&s, "nobody chosen", &info(&me, &me, None, false, "8"));
        assert_eq!(wait(&s, Some(start), Duration::from_millis(20)).await["messages"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn an_answer_between_two_waits_is_not_missed() {
        let s = shared();
        let me = format!("{ME}@s.whatsapp.net");
        let first = wait(&s, None, Duration::ZERO).await;
        assert_eq!(first["messages"], serde_json::json!([]));
        say(&s, "quick answer", &info(&me, &me, None, false, "1"));
        let next = wait(&s, first["after"].as_u64(), Duration::ZERO).await;
        assert_eq!(next["messages"][0]["text"], "quick answer");
        assert_eq!(wait(&s, next["after"].as_u64(), Duration::ZERO).await["messages"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_reply_says_which_message_it_answers() {
        let s = shared();
        let me = format!("{ME}@s.whatsapp.net");
        // Sent under the number, answered under the private id.
        for (id, text) in [("A", "first question"), ("B", "second question")] {
            s.store.insert_message(&crate::store::NewMessage {
                chat_jid: &me, id, sender: "me", sender_alt: None, from_me: true, ts: 1, push_name: None,
                message: &wa::Message::text(text),
            });
        }
        let quoting = |id: &str, copy: &str| {
            let quote = whatsapp_rust::wacore::proto_helpers::build_quote_context(id, "1@s.whatsapp.net", &wa::Message::text(copy));
            wa::Message::text_with_context("yes", quote)
        };
        let from = |id| info("99@lid", "99@lid", Some(&me), false, id);
        let start = s.inbox.newest();
        note(&s, &quoting("A", "first question"), &from("1"), None);
        note(&s, &quoting("gone", "an old one"), &from("2"), None);
        say(&s, "plain", &from("3"));
        let mut thumb = wa::Message::default();
        let mut reaction = wa::message::ReactionMessage::default();
        reaction.key.get_or_insert_default().id = Some("B".into());
        reaction.text = Some("👍".into());
        thumb.reaction_message = reaction.into();
        note(&s, &thumb, &from("4"), None);

        let got = serde_json::to_value(s.inbox.after(start).await).unwrap();
        assert_eq!(got[0]["reply_to"], serde_json::json!({"id": "A", "from_me": true, "kind": "text", "text": "first question"}));
        assert_eq!(got[1]["reply_to"], serde_json::json!({"id": "gone", "from_me": null, "kind": "text", "text": "an old one"}));
        assert!(got[2].get("reply_to").is_none());
        assert_eq!(got[3]["reply_to"]["text"], "second question");

        // The saved chat knows it too.
        s.store.insert_message(&crate::store::NewMessage {
            chat_jid: "99@lid", id: "1", sender: "99@lid", sender_alt: None, from_me: false, ts: 2, push_name: None,
            message: &quoting("A", "first question"),
        });
        assert_eq!(s.store.get_messages("99@lid", 5, None)[0].reply_to.as_ref().unwrap().text.as_deref(), Some("first question"));
    }

    fn protocol(kind: wa::message::protocol_message::Type, id: &str, text: Option<&str>) -> wa::Message {
        let mut p = wa::message::ProtocolMessage::default();
        p.r#type = Some(kind);
        p.key.get_or_insert_default().id = Some(id.into());
        if let Some(text) = text {
            p.edited_message = wa::Message::text(text).into();
        }
        let mut m = wa::Message::default();
        m.protocol_message = p.into();
        m
    }

    /// Like the app does with every message that comes in.
    fn receive(s: &Shared, m: &wa::Message, i: &MessageInfo) {
        crate::wa::save_inbound(&s.store, m, i);
        note(s, m, i, None);
    }

    #[tokio::test]
    async fn edits_and_deletes_arrive_and_only_count_from_the_author() {
        use wa::message::protocol_message::Type::{MESSAGE_EDIT, REVOKE};
        let s = shared();
        let me = format!("{ME}@s.whatsapp.net");
        let from = |id| info("99@lid", "99@lid", Some(&me), false, id);
        let start = s.inbox.newest();
        receive(&s, &wa::Message::text("delete it"), &from("A"));
        receive(&s, &wa::Message::text("send at 5"), &from("B"));
        let seen = s.inbox.after(start).await.last().unwrap().n;
        receive(&s, &protocol(REVOKE, "A", None), &from("C"));
        receive(&s, &protocol(MESSAGE_EDIT, "B", Some("send at 6")), &from("D"));
        receive(&s, &protocol(MESSAGE_EDIT, "B", Some("send at 6")), &from("D"));
        let line = |m: &Incoming| (m.kind.clone(), m.id.clone(), m.text.clone());
        let got: Vec<_> = s.inbox.after(seen).await.iter().map(line).collect();
        assert_eq!(got, [("deleted".into(), "A".into(), None), ("edited".into(), "B".into(), Some("send at 6".into()))]);
        // Whoever reads only now never sees the old words.
        let all = s.inbox.after(start).await;
        assert_eq!((all[0].text.as_deref(), all[1].text.as_deref()), (None, Some("send at 6")));

        // Delivered once more: stays deleted and edited.
        receive(&s, &wa::Message::text("delete it"), &from("A"));
        receive(&s, &wa::Message::text("send at 5"), &from("B"));
        let saved = s.store.get_messages("99@lid", 9, None);
        let of = |id: &str| saved.iter().find(|m| m.id == id).unwrap();
        assert_eq!((of("A").kind.as_str(), &of("A").text), ("deleted", &None));
        assert_eq!((of("B").edited, of("B").text.as_deref()), (true, Some("send at 6")));
        assert_eq!(describe(&s.store.raw_message("99@lid", "B").unwrap().0).1.as_deref(), Some("send at 6"));

        // Nobody can change another person's message, not even the chosen number.
        let now = s.inbox.newest();
        let other = "447700900456@s.whatsapp.net";
        receive(&s, &protocol(REVOKE, "B", None), &info(other, other, None, false, "E"));
        s.store.insert_message(&crate::store::NewMessage {
            chat_jid: &me, id: "mine", sender: "me", sender_alt: None, from_me: true, ts: 1, push_name: None,
            message: &wa::Message::text("from the agent"),
        });
        receive(&s, &protocol(MESSAGE_EDIT, "mine", Some("forged")), &from("F"));
        assert_eq!(s.inbox.newest(), now);
        assert_eq!(s.store.get_messages(&me, 1, None)[0].text.as_deref(), Some("from the agent"));
        assert_eq!(s.store.get_messages("99@lid", 9, None).iter().find(|m| m.id == "B").unwrap().kind, "text");
    }

    #[tokio::test]
    async fn one_chat_reads_as_one_and_forwards_are_marked() {
        let s = shared();
        let me = format!("{ME}@s.whatsapp.net");
        let start = s.inbox.newest();
        s.store.insert_message(&crate::store::NewMessage {
            chat_jid: &me, id: "mine", sender: "me", sender_alt: None, from_me: true, ts: 1, push_name: None,
            message: &wa::Message::text("hello from the agent"),
        });
        let i = |id| {
            let mut i = info("99@lid", "99@lid", Some(&me), false, id);
            i.push_name = "Someone".into();
            i
        };
        receive(&s, &wa::Message::text("hello back"), &i("A"));
        let mut context = wa::ContextInfo::default();
        context.is_forwarded = Some(true);
        receive(&s, &wa::Message::text_with_context("hello all", context), &i("B"));

        for chat in [me.as_str(), "99@lid"] {
            let rows = s.store.get_messages(chat, 9, None);
            let mut ids: Vec<_> = rows.iter().map(|m| m.id.as_str()).collect();
            ids.sort();
            assert_eq!(ids, ["A", "B", "mine"], "{chat}");
            assert!(rows.iter().all(|m| m.forwarded == (m.id == "B")));
            assert_eq!(s.store.search_messages("hello", Some(chat), 9).len(), 3, "{chat}");
        }
        let heard: Vec<_> = s.inbox.after(start).await.iter().map(|m| m.forwarded).collect();
        assert_eq!(heard, [false, true]);
    }

    #[tokio::test]
    async fn the_waiting_list_survives_a_restart() {
        let s = shared();
        let me = format!("{ME}@s.whatsapp.net");
        let start = s.inbox.newest();
        for i in 0..KEEP + 5 {
            say(&s, &format!("m{i}"), &info(&me, &me, None, false, &format!("id{i}")));
        }
        let again = Inbox::open(s.store.clone());
        assert!(again.newest() >= s.inbox.newest());
        assert_eq!(again.after(start).await, s.inbox.after(start).await);
        assert_eq!(again.after(start).await.len(), KEEP);
        again.clear();
        assert!(Inbox::open(s.store.clone()).recent.lock().unwrap().is_empty());
    }

    async fn ask(port: u16, path: &str, host: &str) -> BufReader<tokio::net::TcpStream> {
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        c.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await.unwrap();
        BufReader::new(c)
    }

    /// The next line that contains `part`.
    async fn line(c: &mut BufReader<tokio::net::TcpStream>, part: &str) -> String {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut l = String::new();
                assert!(c.read_line(&mut l).await.unwrap() > 0, "closed before {part}");
                if l.contains(part) {
                    return l;
                }
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_listener_gets_each_message_as_it_arrives() {
        let s = shared();
        let me = format!("{ME}@s.whatsapp.net");
        let listener = crate::mcp::bind(0).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(crate::mcp::serve(s.clone(), listener));

        let mut c = ask(port, "/listen", "127.0.0.1").await;
        line(&mut c, "listening_to").await;
        say(&s, "first", &info(&me, &me, None, false, "1"));
        let first: serde_json::Value = serde_json::from_str(&line(&mut c, "first").await).unwrap();
        drop(c);

        // Written while nobody listened: not lost.
        say(&s, "second", &info(&me, &me, None, false, "2"));
        let mut c = ask(port, &format!("/listen?after={}", first["n"]), "localhost").await;
        line(&mut c, "second").await;
        say(&s, "third", &info(&me, &me, None, false, "3"));
        line(&mut c, "third").await;

        // With `once` it stays open until something is written, then ends.
        let after = s.inbox.newest();
        let mut c = ask(port, &format!("/listen?once=true&after={after}"), "127.0.0.1").await;
        line(&mut c, "listening_to").await;
        let mut rest = String::new();
        let quiet = tokio::time::timeout(Duration::from_millis(300), async {
            while !rest.ends_with("\r\n0\r\n") {
                assert!(c.read_line(&mut rest).await.unwrap() > 0);
            }
        });
        assert!(quiet.await.is_err(), "ended before anything was written");
        say(&s, "fourth", &info(&me, &me, None, false, "4"));
        line(&mut c, "fourth").await;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut l = String::new();
                assert!(c.read_line(&mut l).await.unwrap() > 0);
                if l == "0\r\n" {
                    break; // the end of the answer
                }
            }
        })
        .await
        .unwrap();

        line(&mut ask(port, "/listen", "evil.example").await, "403").await;
        *s.recipient.lock().unwrap() = None;
        line(&mut ask(port, "/listen", "127.0.0.1").await, "409").await;
    }
}
