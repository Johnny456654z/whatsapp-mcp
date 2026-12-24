//! Local chat history. A linked device cannot ask WhatsApp for past
//! messages, so everything that arrives (history sync + live messages) is
//! kept here for the MCP tools to read.

use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use whatsapp_rust::waproto::whatsapp::message::protocol_message::Type;
use whatsapp_rust::prelude::*;

pub struct Store {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatRow {
    pub jid: String,
    pub name: Option<String>,
    pub last_message_time: Option<String>,
    pub last_message: Option<String>,
    pub unread: i64,
    pub archived: bool,
    pub is_group: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageRow {
    pub chat_jid: String,
    pub id: String,
    pub sender: String,
    pub sender_name: Option<String>,
    pub from_me: bool,
    pub time: String,
    pub kind: String,
    pub text: Option<String>,
    /// The text was changed after it was sent; this is the new one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    /// Passed on from another chat, so not the sender's own words.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forwarded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ReplyTo>,
}

/// The message that another one answers (swiped on) or reacts to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplyTo {
    pub id: String,
    /// Whether the linked account sent it. Unknown if it isn't in the history.
    pub from_me: Option<bool>,
    pub kind: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContactRow {
    pub jid: String,
    pub name: Option<String>,
    pub push_name: Option<String>,
    pub alt_jid: Option<String>,
}

/// One message ready to insert.
pub struct NewMessage<'a> {
    pub chat_jid: &'a str,
    pub id: &'a str,
    pub sender: &'a str,
    pub sender_alt: Option<&'a str>,
    pub from_me: bool,
    pub ts: i64,
    pub push_name: Option<&'a str>,
    pub message: &'a wa::Message,
}

/// The id of the message this one answers or reacts to, and the copy of it
/// that came along, if any.
fn target(msg: &wa::Message) -> Option<(&str, Option<&wa::Message>)> {
    if let Some(r) = msg.get_base_message().reaction_message.as_option() {
        return Some((r.key.id.as_deref()?, None));
    }
    let context = msg.context_info()?;
    Some((context.stanza_id.as_deref()?, context.quoted_message.as_option()))
}

pub fn forwarded(msg: &wa::Message) -> bool {
    msg.context_info().and_then(|c| c.is_forwarded) == Some(true)
}

/// What a message does to an earlier one, by that one's id.
pub enum Change<'a> {
    Edit(&'a str, Option<String>),
    Delete(&'a str),
}

pub fn change(msg: &wa::Message) -> Option<Change<'_>> {
    let p = msg.protocol_message.as_option()?;
    let id = p.key.as_option()?.id.as_deref()?;
    match p.r#type? {
        Type::MESSAGE_EDIT => Some(Change::Edit(id, describe(p.edited_message.as_option()?).1)),
        Type::REVOKE => Some(Change::Delete(id)),
        _ => None,
    }
}

fn fmt_ts(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// Short kind label plus the readable text (body or caption) of a message.
pub fn describe(msg: &wa::Message) -> (&'static str, Option<String>) {
    let m = msg.get_base_message();
    let text = m.text_content().or_else(|| m.get_caption()).map(str::to_string);
    let kind = if m.image_message.as_option().is_some() {
        "image"
    } else if m.video_message.as_option().is_some() {
        "video"
    } else if m.audio_message.as_option().is_some() {
        "audio"
    } else if m.document_message.as_option().is_some() {
        "document"
    } else if m.sticker_message.as_option().is_some() {
        "sticker"
    } else if m.reaction_message.as_option().is_some() {
        "reaction"
    } else if m.location_message.as_option().is_some() || m.live_location_message.as_option().is_some() {
        "location"
    } else if m.contact_message.as_option().is_some() || m.contacts_array_message.as_option().is_some() {
        "contact"
    } else if m.protocol_message.as_option().is_some() {
        "protocol"
    } else if text.is_some() {
        "text"
    } else {
        "other"
    };
    let text = match kind {
        "reaction" => m
            .reaction_message
            .as_option()
            .and_then(|r| r.text.clone())
            .map(|e| format!("reacted {e}")),
        "document" => text.or_else(|| {
            m.document_message
                .as_option()
                .and_then(|d| d.file_name.clone())
        }),
        _ => text,
    };
    (kind, text)
}

impl Store {
    pub fn open() -> anyhow::Result<Self> {
        Self::with(Connection::open(crate::config::messages_db_path())?)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::with(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn with(conn: Connection) -> anyhow::Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS chats(
                jid TEXT PRIMARY KEY, name TEXT, last_ts INTEGER,
                unread INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS messages(
                chat_jid TEXT NOT NULL, id TEXT NOT NULL, sender TEXT NOT NULL,
                sender_alt TEXT, from_me INTEGER NOT NULL, ts INTEGER NOT NULL,
                push_name TEXT, kind TEXT NOT NULL, text TEXT, raw BLOB,
                PRIMARY KEY(chat_jid, id));
             CREATE INDEX IF NOT EXISTS messages_ts ON messages(chat_jid, ts);
             CREATE TABLE IF NOT EXISTS contacts(
                jid TEXT PRIMARY KEY, name TEXT, push_name TEXT, alt_jid TEXT);
             CREATE TABLE IF NOT EXISTS inbox(n INTEGER PRIMARY KEY, stanza TEXT NOT NULL, line TEXT NOT NULL);",
        )?;
        // Added in 0.1.6.
        if conn.prepare("SELECT edited FROM messages").is_err() {
            conn.execute_batch("ALTER TABLE messages ADD COLUMN edited INTEGER NOT NULL DEFAULT 0")?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn insert_message(&self, m: &NewMessage<'_>) {
        let (kind, text) = describe(m.message);
        // Receipts, key distribution and similar carry nothing to show.
        if kind == "protocol" || (kind == "other" && text.is_none()) {
            return;
        }
        let raw = m.message.encode_to_vec();
        let c = self.conn();
        let _ = c.execute(
            "INSERT INTO messages(chat_jid,id,sender,sender_alt,from_me,ts,push_name,kind,text,raw)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(chat_jid,id) DO UPDATE SET kind=excluded.kind, text=excluded.text, raw=excluded.raw
               WHERE edited=0 AND kind<>'deleted'",
            params![m.chat_jid, m.id, m.sender, m.sender_alt, m.from_me, m.ts, m.push_name, kind, text, raw],
        );
        let _ = c.execute(
            "INSERT INTO chats(jid,last_ts) VALUES(?1,?2)
             ON CONFLICT(jid) DO UPDATE SET last_ts=MAX(COALESCE(last_ts,0), excluded.last_ts)",
            params![m.chat_jid, m.ts],
        );
        if !m.from_me
            && let Some(name) = m.push_name.filter(|n| !n.is_empty())
        {
            let _ = c.execute(
                "INSERT INTO contacts(jid,push_name,alt_jid) VALUES(?1,?2,?3)
                 ON CONFLICT(jid) DO UPDATE SET push_name=excluded.push_name,
                   alt_jid=COALESCE(excluded.alt_jid, alt_jid)",
                params![m.sender, name, m.sender_alt],
            );
        }
    }

    /// Whether one of `who` (or this account, with `from_me`) wrote message
    /// `id`. `None` if it isn't in the history.
    pub fn wrote(&self, id: &str, who: &[String], from_me: bool) -> Option<bool> {
        let (all, theirs): (i64, i64) = self
            .conn()
            .query_row(
                &format!("SELECT COUNT(*), COALESCE(SUM({}),0) FROM messages WHERE id=?1", Self::WROTE),
                params![id, from_me, serde_json::json!(who).to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        (all > 0).then_some(theirs > 0)
    }

    /// The library can't know who wrote the earlier message, so that is
    /// checked here: only its author may edit or delete it.
    const WROTE: &'static str = "from_me=?2 AND (?2 OR sender IN (SELECT value FROM json_each(?3))
        OR COALESCE(sender_alt,'') IN (SELECT value FROM json_each(?3)))";

    pub fn apply(&self, change: &Change<'_>, who: &[String], from_me: bool) {
        let who = serde_json::json!(who).to_string();
        let c = self.conn();
        let _ = match change {
            Change::Edit(id, text) => c.execute(
                &format!("UPDATE messages SET text=?4, edited=1 WHERE id=?1 AND kind<>'deleted' AND {}", Self::WROTE),
                params![id, from_me, who, text],
            ),
            Change::Delete(id) => c.execute(
                &format!("UPDATE messages SET kind='deleted', text=NULL, raw=NULL WHERE id=?1 AND {}", Self::WROTE),
                params![id, from_me, who],
            ),
        };
    }

    /// The waiting list of [`crate::inbox`], oldest first.
    pub fn inbox(&self) -> Vec<(i64, String, String)> {
        let c = self.conn();
        let Ok(mut stmt) = c.prepare("SELECT n, stanza, line FROM inbox ORDER BY n") else {
            return vec![];
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn save_inbox(&self, n: i64, stanza: &str, line: &str) {
        let _ = self
            .conn()
            .execute("INSERT OR REPLACE INTO inbox(n,stanza,line) VALUES(?1,?2,?3)", params![n, stanza, line]);
    }

    /// Drops everything before number `n`.
    pub fn trim_inbox(&self, n: i64) {
        let _ = self.conn().execute("DELETE FROM inbox WHERE n<?1", params![n]);
    }

    pub fn upsert_chat(&self, jid: &str, name: Option<&str>, last_ts: Option<i64>, unread: Option<i64>, archived: Option<bool>) {
        let _ = self.conn().execute(
            "INSERT INTO chats(jid,name,last_ts,unread,archived) VALUES(?1,?2,?3,COALESCE(?4,0),COALESCE(?5,0))
             ON CONFLICT(jid) DO UPDATE SET
               name=COALESCE(excluded.name, name),
               last_ts=MAX(COALESCE(last_ts,0), COALESCE(excluded.last_ts,0)),
               unread=COALESCE(?4, unread),
               archived=COALESCE(?5, archived)",
            params![jid, name, last_ts, unread, archived],
        );
    }

    pub fn upsert_contact(&self, jid: &str, name: Option<&str>, push_name: Option<&str>, alt_jid: Option<&str>) {
        let _ = self.conn().execute(
            "INSERT INTO contacts(jid,name,push_name,alt_jid) VALUES(?1,?2,?3,?4)
             ON CONFLICT(jid) DO UPDATE SET
               name=COALESCE(excluded.name, name),
               push_name=COALESCE(excluded.push_name, push_name),
               alt_jid=COALESCE(excluded.alt_jid, alt_jid)",
            params![jid, name, push_name, alt_jid],
        );
    }

    pub fn set_archived(&self, jid: &str, archived: bool) {
        self.upsert_chat(jid, None, None, None, Some(archived));
    }

    pub fn delete_chat(&self, jid: &str) {
        let c = self.conn();
        let _ = c.execute("DELETE FROM messages WHERE chat_jid=?1", params![jid]);
        let _ = c.execute("DELETE FROM chats WHERE jid=?1", params![jid]);
    }

    pub fn delete_message(&self, chat_jid: &str, id: &str) {
        let _ = self.conn().execute(
            "DELETE FROM messages WHERE chat_jid=?1 AND id=?2",
            params![chat_jid, id],
        );
    }

    pub fn list_chats(&self, query: Option<&str>, limit: i64, include_archived: bool) -> Vec<ChatRow> {
        let like = format!("%{}%", query.unwrap_or(""));
        let c = self.conn();
        let mut stmt = match c.prepare(
            "SELECT c.jid,
                    COALESCE(c.name, ct.name, ct.push_name),
                    c.last_ts, c.unread, c.archived,
                    (SELECT COALESCE(m.text, '['||m.kind||']') FROM messages m
                      WHERE m.chat_jid=c.jid ORDER BY m.ts DESC LIMIT 1)
             FROM chats c LEFT JOIN contacts ct ON ct.jid=c.jid OR ct.alt_jid=c.jid
             WHERE (c.jid LIKE ?1 OR COALESCE(c.name, ct.name, ct.push_name,'') LIKE ?1)
               AND (?2 OR c.archived=0)
             GROUP BY c.jid
             ORDER BY COALESCE(c.last_ts,0) DESC LIMIT ?3",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map(params![like, include_archived, limit], |r| {
            let jid: String = r.get(0)?;
            let last_ts: Option<i64> = r.get(2)?;
            Ok(ChatRow {
                is_group: jid.ends_with("@g.us"),
                jid,
                name: r.get(1)?,
                last_message_time: last_ts.filter(|t| *t > 0).map(fmt_ts),
                unread: r.get(3)?,
                archived: r.get::<_, i64>(4)? != 0,
                last_message: r.get(5)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    fn message_rows(&self, sql: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<MessageRow> {
        let c = self.conn();
        let Ok(mut stmt) = c.prepare(sql) else {
            return vec![];
        };
        let rows: Vec<(MessageRow, Option<Vec<u8>>)> = stmt.query_map(p, |r| {
            Ok((MessageRow {
                chat_jid: r.get(0)?,
                id: r.get(1)?,
                sender: r.get(2)?,
                sender_name: r.get(3)?,
                from_me: r.get::<_, i64>(4)? != 0,
                time: fmt_ts(r.get(5)?),
                kind: r.get(6)?,
                text: r.get(7)?,
                edited: r.get::<_, i64>(9)? != 0,
                forwarded: false,
                reply_to: None,
            }, r.get(8)?))
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();
        rows.into_iter()
            .map(|(mut row, raw)| {
                let msg = raw.and_then(|raw| wa::Message::decode_from_slice(&raw).ok());
                row.forwarded = msg.as_ref().is_some_and(forwarded);
                row.reply_to = msg.and_then(|m| Self::find_target(&c, &m));
                row
            })
            .collect()
    }

    /// Which message `msg` answers or reacts to. Our own copy comes first: it
    /// also says who sent it.
    pub fn reply_to(&self, msg: &wa::Message) -> Option<ReplyTo> {
        Self::find_target(&self.conn(), msg)
    }

    fn find_target(c: &Connection, msg: &wa::Message) -> Option<ReplyTo> {
        let (id, copy) = target(msg)?;
        // By id alone: a chat can be stored under its number and its private id.
        let known = c
            .query_row("SELECT from_me, kind, text FROM messages WHERE id=?1 LIMIT 1", params![id], |r| {
                Ok((r.get::<_, i64>(0)? != 0, r.get(1)?, r.get(2)?))
            })
            .optional()
            .ok()
            .flatten();
        let (from_me, kind, text) = match known {
            Some((from_me, kind, text)) => (Some(from_me), Some(kind), text),
            None => match copy.map(describe) {
                Some((kind, text)) => (None, Some(kind.to_string()), text),
                None => (None, None, None),
            },
        };
        Some(ReplyTo { id: id.to_string(), from_me, kind, text })
    }

    const MSG_COLS: &'static str = "m.chat_jid, m.id, m.sender,
        COALESCE((SELECT COALESCE(ct.name, ct.push_name) FROM contacts ct
                  WHERE ct.jid=m.sender OR ct.alt_jid=m.sender OR ct.jid=m.sender_alt LIMIT 1), m.push_name),
        m.from_me, m.ts, m.kind, m.text, m.raw, m.edited";

    /// Newest-last page of a chat. `before_ts` pages further back.
    pub fn get_messages(&self, chat_jid: &str, limit: i64, before_ts: Option<i64>) -> Vec<MessageRow> {
        let sql = format!(
            "SELECT * FROM (SELECT {} FROM messages m WHERE m.chat_jid IN (SELECT value FROM json_each(?1)) AND m.ts < ?2
             ORDER BY m.ts DESC LIMIT ?3) ORDER BY 6 ASC",
            Self::MSG_COLS
        );
        let before = before_ts.unwrap_or(i64::MAX);
        self.message_rows(&sql, &[&self.same_chat(chat_jid), &before, &limit])
    }

    pub fn search_messages(&self, query: &str, chat_jid: Option<&str>, limit: i64) -> Vec<MessageRow> {
        let sql = format!(
            "SELECT {} FROM messages m WHERE m.text LIKE ?1 AND (?2 IS NULL OR m.chat_jid IN (SELECT value FROM json_each(?2)))
             ORDER BY m.ts DESC LIMIT ?3",
            Self::MSG_COLS
        );
        let like = format!("%{query}%");
        self.message_rows(&sql, &[&like, &chat_jid.map(|c| self.same_chat(c)), &limit])
    }

    pub fn search_contacts(&self, query: &str, limit: i64) -> Vec<ContactRow> {
        let like = format!("%{query}%");
        let c = self.conn();
        let Ok(mut stmt) = c.prepare(
            "SELECT jid, name, push_name, alt_jid FROM contacts
             WHERE jid LIKE ?1 OR name LIKE ?1 OR push_name LIKE ?1 OR alt_jid LIKE ?1
             ORDER BY COALESCE(name, push_name) LIMIT ?2",
        ) else {
            return vec![];
        };
        stmt.query_map(params![like, limit], |r| {
            Ok(ContactRow {
                jid: r.get(0)?,
                name: r.get(1)?,
                push_name: r.get(2)?,
                alt_jid: r.get(3)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// The phone-number JID linked to a LID (or the other way round), if known.
    pub fn linked_jids(&self, jid: &str) -> Vec<String> {
        let c = self.conn();
        let Ok(mut stmt) = c.prepare(
            "SELECT alt_jid FROM contacts WHERE jid=?1 AND alt_jid IS NOT NULL
             UNION SELECT jid FROM contacts WHERE alt_jid=?1",
        ) else {
            return vec![];
        };
        stmt.query_map(params![jid], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Every id one chat is stored under, as a JSON list. What a person writes
    /// often comes under a private id, the answers go to the phone number.
    fn same_chat(&self, jid: &str) -> String {
        let mut ids = self.linked_jids(jid);
        ids.push(jid.to_string());
        serde_json::json!(ids).to_string()
    }

    /// The stored message (decoded proto), its sender and from_me flag.
    pub fn raw_message(&self, chat_jid: &str, id: &str) -> Option<(wa::Message, String, bool, i64)> {
        type Row = (Vec<u8>, String, i64, i64, Option<String>);
        let row: Option<Row> = self
            .conn()
            .query_row(
                "SELECT raw, sender, from_me, ts, CASE WHEN edited THEN text END FROM messages WHERE chat_jid=?1 AND id=?2",
                params![chat_jid, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (raw, sender, from_me, ts, edited) = row?;
        let mut msg = wa::Message::decode_from_slice(&raw).ok()?;
        // What was received stays as it was; an edit is put on top.
        if let Some(text) = edited.filter(|_| describe(&msg).0 == "text") {
            msg = match msg.context_info().cloned() {
                Some(context) => wa::Message::text_with_context(text, context),
                None => wa::Message::text(text),
            };
        }
        Some((msg, sender, from_me != 0, ts))
    }

    pub fn counts(&self) -> (i64, i64) {
        let c = self.conn();
        let chats = c.query_row("SELECT COUNT(*) FROM chats", [], |r| r.get(0)).unwrap_or(0);
        let msgs = c.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0)).unwrap_or(0);
        (chats, msgs)
    }
}
