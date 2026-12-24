//! The MCP server: WhatsApp tools over Streamable HTTP on 127.0.0.1.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::schemars::{self, JsonSchema};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use serde::Deserialize;
use whatsapp_rust::prelude::*;

use crate::store::NewMessage;
use crate::wa::{McpStatus, Shared, WaStatus};

type ToolResult = Result<String, String>;

#[derive(Clone)]
pub struct WaMcp {
    shared: Arc<Shared>,
}

fn json(v: &impl serde::Serialize) -> ToolResult {
    serde_json::to_string_pretty(v).map_err(|e| e.to_string())
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Accepts a full JID ("123@s.whatsapp.net", "123@g.us", "123@lid") or a
/// phone number in international format ("+44 7700 900123").
pub fn parse_jid(s: &str) -> Result<Jid, String> {
    let s = s.trim();
    if s.contains('@') {
        return s.parse::<Jid>().map_err(|e| format!("Invalid JID '{s}': {e}"));
    }
    let digits = crate::phone::normalize(s, crate::phone::home_code().as_deref()).map_err(|e| {
        format!("'{s}' is not a JID or phone number ({e}). Use international format like +447700900123, or a JID from list_chats.")
    })?;
    Ok(Jid::pn(digits))
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---------- parameter types ----------

#[derive(Deserialize, JsonSchema)]
struct ListChatsArgs {
    /// Filter by chat name, phone number or JID (optional).
    query: Option<String>,
    /// Max chats to return (default 50).
    limit: Option<i64>,
    /// Include archived chats (default false).
    include_archived: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
struct GetMessagesArgs {
    /// Chat JID (from list_chats) or phone number.
    chat: String,
    /// Max messages (default 50, newest last).
    limit: Option<i64>,
    /// Only messages older than this unix timestamp (seconds), to page back.
    before_unix: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
struct WaitArgs {
    /// Only messages after this number: pass the `after` of the last result, so
    /// that nothing written in between is missed. Leave out the first time.
    after: Option<u64>,
    /// How long to wait at most (default 50, up to 600). Stay below your own time limit for tools.
    seconds: Option<u64>,
}

#[derive(Deserialize, JsonSchema)]
struct SearchMessagesArgs {
    /// Text to look for (case-insensitive substring).
    query: String,
    /// Limit the search to one chat (optional).
    chat: Option<String>,
    limit: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
struct SearchContactsArgs {
    /// Name, phone number or JID fragment.
    query: String,
    limit: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
struct PhonesArgs {
    /// Phone numbers in international format, e.g. ["+447700900123"].
    phones: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
struct JidsArgs {
    /// JIDs or phone numbers.
    jids: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
struct SendTextArgs {
    /// The chosen number, in international format.
    to: String,
    text: String,
    /// Id of a message in this chat to answer, like swiping on it (optional).
    reply_to: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct SendFileArgs {
    /// The chosen number, in international format.
    to: String,
    /// Absolute path of a local file to send.
    path: String,
    caption: Option<String>,
    /// Force how it is sent: "image", "video", "audio", "voice", "document". Default: by file extension.
    send_as: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct SendLocationArgs {
    /// The chosen number, in international format.
    to: String,
    latitude: f64,
    longitude: f64,
    name: Option<String>,
    address: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct SendPollArgs {
    /// The chosen number, in international format.
    to: String,
    question: String,
    options: Vec<String>,
    /// How many options a voter may pick (default 1).
    selectable_count: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
struct MessageArgs {
    /// The message's chat: its jid or phone number.
    chat: String,
    /// Message id (from get_messages / search_messages).
    message_id: String,
}

#[derive(Deserialize, JsonSchema)]
struct ReactArgs {
    /// The chosen number, or the message's chat.
    chat: String,
    message_id: String,
    /// Emoji to react with; empty string removes your reaction.
    emoji: String,
}

#[derive(Deserialize, JsonSchema)]
struct EditArgs {
    /// The chosen number, or the message's chat.
    chat: String,
    /// Id of a message you sent.
    message_id: String,
    new_text: String,
}

#[derive(Deserialize, JsonSchema)]
struct DeleteArgs {
    chat: String,
    message_id: String,
    /// true = delete for everyone (only your own recent messages); false = delete just for you.
    for_everyone: bool,
}

#[derive(Deserialize, JsonSchema)]
struct ForwardArgs {
    chat: String,
    message_id: String,
    /// The chosen number, in international format.
    to: String,
}

#[derive(Deserialize, JsonSchema)]
struct ChatArgs {
    chat: String,
}

#[derive(Deserialize, JsonSchema)]
struct ChatFlagArgs {
    chat: String,
    /// true to turn on (archive / pin / mark read), false to undo.
    value: bool,
}

#[derive(Deserialize, JsonSchema)]
struct MuteArgs {
    chat: String,
    /// false to unmute.
    mute: bool,
    /// Mute for this many hours; omit to mute indefinitely.
    hours: Option<u32>,
}

#[derive(Deserialize, JsonSchema)]
struct TypingArgs {
    /// The chosen number, in international format.
    chat: String,
    /// "typing", "recording" or "paused".
    state: String,
}

#[derive(Deserialize, JsonSchema)]
struct PresenceArgs {
    /// true = show online, false = offline.
    online: bool,
}

#[derive(Deserialize, JsonSchema)]
struct GroupArgs {
    /// Group JID (ends in @g.us).
    group: String,
}

#[derive(Deserialize, JsonSchema)]
struct InviteLinkArgs {
    group: String,
    /// true to revoke the old link and make a new one.
    reset: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
struct BlockArgs {
    contact: String,
    /// true to block, false to unblock.
    block: bool,
}

#[derive(Deserialize, JsonSchema)]
struct TextArgs {
    text: String,
}

impl WaMcp {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    fn port(&self) -> u16 {
        match *self.shared.mcp.lock().unwrap() {
            McpStatus::Listening(port) => port,
            _ => crate::config::DEFAULT_PORT,
        }
    }

    fn client(&self) -> Result<Arc<Client>, String> {
        match (self.shared.status(), self.shared.client()) {
            (WaStatus::Connected, Some(c)) => Ok(c),
            (status, _) => Err(format!(
                "WhatsApp is not connected (status: {status:?}). Open the WhatsApp MCP app and link your phone."
            )),
        }
    }

    fn remember_sent(&self, to: &Jid, id: &str, message: &wa::Message) {
        let chat = to.to_non_ad_string();
        let me = self.shared.me.lock().unwrap().clone().unwrap_or_else(|| "me".into());
        self.shared.store.insert_message(&NewMessage {
            chat_jid: &chat,
            id,
            sender: &me,
            sender_alt: None,
            from_me: true,
            ts: now_secs(),
            push_name: None,
            message,
        });
    }

    /// Refuses any chat other than the number chosen in the app's window.
    /// With no number chosen, everything is refused. A chat addressed by its
    /// private id (…@lid) passes only if the local history links that id to
    /// the chosen phone number.
    fn allowed(&self, jid: &Jid) -> Result<(), String> {
        let chat = jid.to_non_ad_string();
        let linked = self.shared.store.linked_jids(&chat);
        check_recipient(self.shared.recipient().as_deref(), &chat, &linked)
    }

    async fn send(&self, to: &str, message: wa::Message) -> ToolResult {
        let jid = parse_jid(to)?;
        self.allowed(&jid)?;
        let client = self.client()?;
        let res = client.send_message(jid.clone(), message.clone()).await.map_err(err)?;
        self.remember_sent(&res.to, res.message_id.as_str(), &message);
        Ok(format!("Sent. message_id={} chat={}", res.message_id.as_str(), res.to))
    }

    /// What every agent gets when it connects, and again from `get_guide`.
    fn guide(&self) -> String {
        let lock = match self.shared.recipient() {
            Some(d) => format!("SENDING IS LOCKED TO ONE NUMBER, chosen by the user in the app: +{d}."),
            None => "SENDING IS OFF: the user has not chosen a number in the app yet.".to_string(),
        };
        format!(
            "Tools for the user's linked WhatsApp account. Chats and messages come from a local history the app keeps. \
             {lock} The user may switch it later; get_status always shows the current one. \
             Nothing can be sent, forwarded, edited or deleted for everyone in any other chat or group: the server refuses it. A group \
             can only be left or given a new invite link. If the user asks to message anyone else, tell them they can switch the number \
             in the app's settings; don't change it for them and don't look for a workaround. Reading chats is not limited. Ask the user before sending, deleting, or changing anything on \
             their account unless they already told you exactly what to send. Read this again at any time with get_guide.\n\n{}",
            crate::inbox::guide(self.port())
        )
    }

    /// What makes a message an answer to message `id` of `chat`.
    fn quote(&self, chat: &str, id: &str) -> Result<wa::ContextInfo, String> {
        let store = &self.shared.store;
        // The same chat can be stored under the number and under the private id.
        let mut chats = store.linked_jids(chat);
        chats.push(chat.to_string());
        chats.extend(self.shared.inbox.chat_of(id));
        let (msg, sender, from_me, _) = chats
            .iter()
            .find_map(|c| store.raw_message(c, id))
            .ok_or_else(|| format!("No message {id} in this chat, or it was deleted. Send it without reply_to."))?;
        let me = self.shared.me.lock().unwrap().clone();
        let author = if from_me { me.ok_or("Not linked yet.")? } else { sender };
        Ok(whatsapp_rust::wacore::proto_helpers::build_quote_context(id, author, &msg))
    }

    /// Look up a stored message and build what's needed to target it.
    fn stored(&self, chat: &str, id: &str) -> Result<(Jid, wa::Message, Option<Jid>, bool, i64), String> {
        let asked = parse_jid(chat)?.to_non_ad_string();
        let store = &self.shared.store;
        // The same chat can be stored under the number and under the private id.
        let mut chats = store.linked_jids(&asked);
        chats.insert(0, asked);
        let (chat_jid, (msg, sender, from_me, ts)) = chats
            .iter()
            .find_map(|c| Some((c.parse::<Jid>().ok()?, store.raw_message(c, id)?)))
            .ok_or_else(|| format!("No stored message {id} in {chat}. Use get_messages to find ids."))?;
        let sender_jid = if from_me { None } else { sender.parse::<Jid>().ok() };
        Ok((chat_jid, msg, sender_jid, from_me, ts))
    }
}

#[tool_router]
impl WaMcp {
    #[tool(description = "How to use these tools and how to talk with the user on WhatsApp. Read it before you do either, unless you already have it.")]
    async fn get_guide(&self) -> ToolResult {
        Ok(self.guide())
    }

    #[tool(description = "Connection status of the linked WhatsApp account, its phone number, the one number sending is locked to (null = sending is off), and how many chats/messages are stored locally.")]
    async fn get_status(&self) -> ToolResult {
        let (chats, messages) = self.shared.store.counts();
        json(&serde_json::json!({
            "whatsapp": format!("{:?}", self.shared.status()),
            "my_number": *self.shared.me.lock().unwrap(),
            "sending_locked_to": self.shared.recipient().map(|d| format!("+{d}")),
            "stored_chats": chats,
            "stored_messages": messages,
            "note": "History comes from what the phone synced when linking plus everything received since.",
        }))
    }

    #[tool(description = "List chats (people and groups), most recent first, with last message preview. Use the returned jid in other tools.")]
    async fn list_chats(&self, Parameters(a): Parameters<ListChatsArgs>) -> ToolResult {
        json(&self.shared.store.list_chats(
            a.query.as_deref(),
            a.limit.unwrap_or(50),
            a.include_archived.unwrap_or(false),
        ))
    }

    #[tool(description = "Read messages from one chat, oldest first. Page back with before_unix. edited: true means the text is the new one; kind deleted means it was taken back.")]
    async fn get_messages(&self, Parameters(a): Parameters<GetMessagesArgs>) -> ToolResult {
        let jid = parse_jid(&a.chat)?;
        json(&self.shared.store.get_messages(&jid.to_non_ad_string(), a.limit.unwrap_or(50), a.before_unix))
    }

    #[tool(description = "Wait until the user writes to you on WhatsApp: returns as soon as the number chosen in the app sends a message, or with an empty list when the time is up. Call it again with the returned `after` to keep the conversation going. Nobody else's messages are ever returned.")]
    async fn wait_for_message(&self, Parameters(a): Parameters<WaitArgs>) -> ToolResult {
        if self.shared.recipient().is_none() {
            return check_recipient(None, "", &[]).map(|()| String::new());
        }
        let limit = std::time::Duration::from_secs(a.seconds.unwrap_or(50).min(600));
        json(&crate::inbox::wait(&self.shared, a.after, limit).await)
    }

    #[tool(description = "Search message text across all chats or one chat.")]
    async fn search_messages(&self, Parameters(a): Parameters<SearchMessagesArgs>) -> ToolResult {
        let chat = match a.chat.as_deref() {
            Some(c) => Some(parse_jid(c)?.to_non_ad_string()),
            None => None,
        };
        json(&self.shared.store.search_messages(&a.query, chat.as_deref(), a.limit.unwrap_or(50)))
    }

    #[tool(description = "Find contacts by name, number or JID among people seen in chats and the synced address book.")]
    async fn search_contacts(&self, Parameters(a): Parameters<SearchContactsArgs>) -> ToolResult {
        json(&self.shared.store.search_contacts(&a.query, a.limit.unwrap_or(50)))
    }

    #[tool(description = "Check which phone numbers have WhatsApp accounts.")]
    async fn check_whatsapp_numbers(&self, Parameters(a): Parameters<PhonesArgs>) -> ToolResult {
        let client = self.client()?;
        let jids = a.phones.iter().map(|p| parse_jid(p)).collect::<Result<Vec<_>, _>>()?;
        let res = client.contacts().is_on_whatsapp(&jids).await.map_err(err)?;
        Ok(format!("{res:#?}"))
    }

    #[tool(description = "Get profile info (about text, verified name, etc.) for contacts.")]
    async fn get_user_info(&self, Parameters(a): Parameters<JidsArgs>) -> ToolResult {
        let client = self.client()?;
        let jids = a.jids.iter().map(|p| parse_jid(p)).collect::<Result<Vec<_>, _>>()?;
        let res = client.contacts().get_user_info(&jids).await.map_err(err)?;
        Ok(format!("{res:#?}"))
    }

    #[tool(description = "Send a text message to the number chosen in the app. Give reply_to to answer one message, like swiping on it.")]
    async fn send_text(&self, Parameters(a): Parameters<SendTextArgs>) -> ToolResult {
        let Some(id) = a.reply_to else {
            return self.send(&a.to, wa::Message::text(a.text)).await;
        };
        let jid = parse_jid(&a.to)?;
        self.allowed(&jid)?;
        let quote = self.quote(&jid.to_non_ad_string(), &id)?;
        self.send(&a.to, wa::Message::text_with_context(a.text, quote)).await
    }

    #[tool(description = "Send a local file to the chosen number as an image, video, audio, voice note or document (picked from the extension unless send_as is given).")]
    async fn send_file(&self, Parameters(a): Parameters<SendFileArgs>) -> ToolResult {
        self.allowed(&parse_jid(&a.to)?)?;
        let client = self.client()?;
        let path = PathBuf::from(&a.path);
        let data = tokio::fs::read(&path).await.map_err(|e| format!("Cannot read {}: {e}", a.path))?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let kind = a.send_as.clone().unwrap_or_else(|| {
            match ext.as_str() {
                "jpg" | "jpeg" | "png" | "webp" => "image",
                "mp4" | "mov" | "3gp" | "m4v" => "video",
                "mp3" | "m4a" | "aac" | "wav" | "amr" => "audio",
                "ogg" | "opus" => "voice",
                _ => "document",
            }
            .to_string()
        });
        let mime = mime_for(&ext);
        let message = crate::media::build(&client, data, &kind, mime, &path, a.caption).await?;
        self.send(&a.to, message).await
    }

    #[tool(description = "Send a location pin to the chosen number.")]
    async fn send_location(&self, Parameters(a): Parameters<SendLocationArgs>) -> ToolResult {
        let mut loc = wa::message::LocationMessage::default();
        loc.degrees_latitude = Some(a.latitude);
        loc.degrees_longitude = Some(a.longitude);
        loc.name = a.name;
        loc.address = a.address;
        let mut m = wa::Message::default();
        m.location_message = MessageField::some(loc);
        self.send(&a.to, m).await
    }

    #[tool(description = "Send a poll to the chosen number.")]
    async fn send_poll(&self, Parameters(a): Parameters<SendPollArgs>) -> ToolResult {
        let jid = parse_jid(&a.to)?;
        self.allowed(&jid)?;
        let client = self.client()?;
        let poll = client
            .polls()
            .create(jid, &a.question, &a.options, a.selectable_count.unwrap_or(1))
            .await
            .map_err(err)?;
        Ok(format!("Poll sent: {poll:?}"))
    }

    #[tool(description = "Download the photo/video/audio/document/sticker of a message to disk and return the file path.")]
    async fn download_media(&self, Parameters(a): Parameters<MessageArgs>) -> ToolResult {
        let client = self.client()?;
        let (chat, msg, _, _, _) = self.stored(&a.chat, &a.message_id)?;
        let (bytes, ext) = crate::media::download(&client, &msg).await?;
        let safe = |s: &str| s.replace(['@', ':', '/', '\\'], "_");
        let file = crate::config::media_dir().join(format!(
            "{}_{}.{}",
            safe(&chat.to_non_ad_string()),
            safe(&a.message_id),
            ext
        ));
        std::fs::write(&file, &bytes).map_err(err)?;
        Ok(format!("Saved {} bytes to {}", bytes.len(), file.display()))
    }

    #[tool(description = "React to a message in the chosen number's chat with an emoji (empty emoji removes the reaction).")]
    async fn react_to_message(&self, Parameters(a): Parameters<ReactArgs>) -> ToolResult {
        self.allowed(&parse_jid(&a.chat)?)?;
        let client = self.client()?;
        let (chat, _, sender, from_me, _) = self.stored(&a.chat, &a.message_id)?;
        let id = MessageId::new(&a.message_id).map_err(err)?;
        let target = MessageRef::new(&chat, id, sender.as_ref(), from_me).map_err(err)?;
        client.send_reaction(&target, &a.emoji).await.map_err(err)?;
        Ok("Reaction sent.".into())
    }

    #[tool(description = "Edit the text of a message you sent to the chosen number.")]
    async fn edit_message(&self, Parameters(a): Parameters<EditArgs>) -> ToolResult {
        self.allowed(&parse_jid(&a.chat)?)?;
        let client = self.client()?;
        let (chat, _, _, from_me, _) = self.stored(&a.chat, &a.message_id)?;
        if !from_me {
            return Err("You can only edit your own messages.".into());
        }
        let id = MessageId::new(&a.message_id).map_err(err)?;
        let target = MessageRef::new(&chat, id, None, true).map_err(err)?;
        client
            .edit_message(EditRequest::new(target, wa::Message::text(a.new_text.clone())))
            .await
            .map_err(err)?;
        self.shared.store.apply(&crate::store::Change::Edit(&a.message_id, Some(a.new_text)), &[], true);
        Ok("Message edited.".into())
    }

    #[tool(description = "Delete a message, for everyone (your own recent messages to the chosen number) or just for you (any chat).")]
    async fn delete_message(&self, Parameters(a): Parameters<DeleteArgs>) -> ToolResult {
        if a.for_everyone {
            self.allowed(&parse_jid(&a.chat)?)?;
        }
        let client = self.client()?;
        let (chat, _, sender, from_me, ts) = self.stored(&a.chat, &a.message_id)?;
        let id = MessageId::new(&a.message_id).map_err(err)?;
        let target = MessageRef::new(&chat, id, sender.as_ref(), from_me).map_err(err)?;
        if a.for_everyone {
            client.revoke_message(&target).await.map_err(err)?;
        } else {
            client
                .chat_actions()
                .delete_message_for_me(&target, false, Some(ts))
                .await
                .map_err(err)?;
        }
        self.shared.store.delete_message(&chat.to_non_ad_string(), &a.message_id);
        Ok("Message deleted.".into())
    }

    #[tool(description = "Forward a stored message from any chat to the chosen number.")]
    async fn forward_message(&self, Parameters(a): Parameters<ForwardArgs>) -> ToolResult {
        let to = parse_jid(&a.to)?;
        self.allowed(&to)?;
        let client = self.client()?;
        let (_, msg, _, _, _) = self.stored(&a.chat, &a.message_id)?;
        let res = client.forward_message(to, &msg).await.map_err(err)?;
        Ok(format!("Forwarded. message_id={}", res.message_id.as_str()))
    }

    #[tool(description = "Mark a chat as read (value=true) or unread (value=false).")]
    async fn mark_chat_read(&self, Parameters(a): Parameters<ChatFlagArgs>) -> ToolResult {
        let client = self.client()?;
        let jid = parse_jid(&a.chat)?;
        client.chat_actions().mark_chat_as_read(&jid, a.value, None).await.map_err(err)?;
        Ok("Done.".into())
    }

    #[tool(description = "Archive (value=true) or unarchive (value=false) a chat.")]
    async fn archive_chat(&self, Parameters(a): Parameters<ChatFlagArgs>) -> ToolResult {
        let client = self.client()?;
        let jid = parse_jid(&a.chat)?;
        if a.value {
            client.chat_actions().archive_chat(&jid, None).await.map_err(err)?;
        } else {
            client.chat_actions().unarchive_chat(&jid, None).await.map_err(err)?;
        }
        self.shared.store.set_archived(&jid.to_non_ad_string(), a.value);
        Ok("Done.".into())
    }

    #[tool(description = "Pin (value=true) or unpin (value=false) a chat.")]
    async fn pin_chat(&self, Parameters(a): Parameters<ChatFlagArgs>) -> ToolResult {
        let client = self.client()?;
        let jid = parse_jid(&a.chat)?;
        if a.value {
            client.chat_actions().pin_chat(&jid).await.map_err(err)?;
        } else {
            client.chat_actions().unpin_chat(&jid).await.map_err(err)?;
        }
        Ok("Done.".into())
    }

    #[tool(description = "Mute or unmute a chat, optionally for a number of hours.")]
    async fn mute_chat(&self, Parameters(a): Parameters<MuteArgs>) -> ToolResult {
        let client = self.client()?;
        let jid = parse_jid(&a.chat)?;
        let actions = client.chat_actions();
        match (a.mute, a.hours) {
            (false, _) => actions.unmute_chat(&jid).await,
            (true, None) => actions.mute_chat(&jid).await,
            (true, Some(h)) => {
                let until = (chrono::Utc::now() + chrono::Duration::hours(h as i64)).timestamp_millis();
                actions.mute_chat_until(&jid, until).await
            }
        }
        .map_err(err)?;
        Ok("Done.".into())
    }

    #[tool(description = "Delete a whole chat from this account (and from the local history).")]
    async fn delete_chat(&self, Parameters(a): Parameters<ChatArgs>) -> ToolResult {
        let client = self.client()?;
        let jid = parse_jid(&a.chat)?;
        client.chat_actions().delete_chat(&jid, false, None).await.map_err(err)?;
        self.shared.store.delete_chat(&jid.to_non_ad_string());
        Ok("Chat deleted.".into())
    }

    #[tool(description = "Show 'typing…' or 'recording audio…' to the chosen number, or clear it with 'paused'.")]
    async fn send_typing(&self, Parameters(a): Parameters<TypingArgs>) -> ToolResult {
        let jid = parse_jid(&a.chat)?;
        self.allowed(&jid)?;
        let client = self.client()?;
        let cs = client.chatstate();
        match a.state.as_str() {
            "typing" => cs.send_composing(&jid).await,
            "recording" => cs.send_recording(&jid).await,
            _ => cs.send_paused(&jid).await,
        }
        .map_err(err)?;
        Ok("Done.".into())
    }

    #[tool(description = "Appear online or offline.")]
    async fn set_presence(&self, Parameters(a): Parameters<PresenceArgs>) -> ToolResult {
        let client = self.client()?;
        if a.online {
            client.presence().set_available().await.map_err(err)?;
        } else {
            client.presence().set_unavailable().await.map_err(err)?;
        }
        Ok("Done.".into())
    }

    #[tool(description = "List the groups this account is in.")]
    async fn list_groups(&self) -> ToolResult {
        let client = self.client()?;
        let groups = client.groups().list_participating().await.map_err(err)?;
        let list: Vec<_> = groups
            .iter()
            .map(|g| serde_json::json!({ "jid": g.id.to_string(), "name": g.subject }))
            .collect();
        json(&list)
    }

    #[tool(description = "Group details: name, description, participants and admins.")]
    async fn get_group_info(&self, Parameters(a): Parameters<GroupArgs>) -> ToolResult {
        let client = self.client()?;
        let jid = parse_jid(&a.group)?;
        let meta = client.groups().fetch_metadata(&jid).await.map_err(err)?;
        Ok(format!("{meta:#?}"))
    }

    #[tool(description = "Get (or reset) a group's invite link.")]
    async fn get_group_invite_link(&self, Parameters(a): Parameters<InviteLinkArgs>) -> ToolResult {
        let client = self.client()?;
        let group = parse_jid(&a.group)?;
        client.groups().get_invite_link(group, a.reset.unwrap_or(false)).await.map_err(err)
    }

    #[tool(description = "Leave a group.")]
    async fn leave_group(&self, Parameters(a): Parameters<GroupArgs>) -> ToolResult {
        let client = self.client()?;
        client.groups().leave(parse_jid(&a.group)?).await.map_err(err)?;
        Ok("Left the group.".into())
    }

    #[tool(description = "Block or unblock a contact.")]
    async fn block_contact(&self, Parameters(a): Parameters<BlockArgs>) -> ToolResult {
        let client = self.client()?;
        let jid = parse_jid(&a.contact)?;
        if a.block {
            client.blocking().block(&jid).await.map_err(err)?;
        } else {
            client.blocking().unblock(&jid).await.map_err(err)?;
        }
        Ok("Done.".into())
    }

    #[tool(description = "List blocked contacts.")]
    async fn get_blocklist(&self) -> ToolResult {
        let client = self.client()?;
        let list = client.blocking().get_blocklist().await.map_err(err)?;
        Ok(format!("{list:#?}"))
    }

    #[tool(description = "Change this account's 'About' text.")]
    async fn set_about(&self, Parameters(a): Parameters<TextArgs>) -> ToolResult {
        let client = self.client()?;
        client.profile().set_status_text(&a.text).await.map_err(err)?;
        Ok("About updated.".into())
    }

    #[tool(description = "Change this account's display name.")]
    async fn set_display_name(&self, Parameters(a): Parameters<TextArgs>) -> ToolResult {
        let client = self.client()?;
        let outcome = client.profile().set_push_name(&a.text).await.map_err(err)?;
        Ok(format!("Display name updated ({outcome:?})."))
    }
}

#[tool_handler]
impl ServerHandler for WaMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("whatsapp", env!("CARGO_PKG_VERSION")))
            .with_instructions(self.guide())
    }
}

/// The send lock. `linked` are the other ids known for the same chat.
pub fn check_recipient(recipient: Option<&str>, chat: &str, linked: &[String]) -> Result<(), String> {
    let Some(number) = recipient else {
        return Err("Blocked: no number has been chosen yet, so sending is off. \
                    Ask the user to open the WhatsApp MCP app and choose the number it may message."
            .into());
    };
    let allowed = format!("{number}@s.whatsapp.net");
    if chat == allowed || linked.contains(&allowed) {
        return Ok(());
    }
    Err(format!(
        "Blocked: this WhatsApp MCP is locked to send only to +{number}. '{chat}' is a different chat. \
         Only the user can switch the number, in the app's settings; don't try another tool or another way."
    ))
}

fn mime_for(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "3gp" => "video/3gpp",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "amr" => "audio/amr",
        "ogg" | "opus" => "audio/ogg; codecs=opus",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into())
}

/// Bind 127.0.0.1:port and serve MCP at /mcp. Returns Err if the port is taken.
pub async fn bind(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(("127.0.0.1", port)).await
}

pub async fn serve(shared: Arc<Shared>, listener: tokio::net::TcpListener) {
    let sh = shared.clone();
    let service = StreamableHttpService::new(
        move || Ok(WaMcp::new(sh.clone())),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default(),
    );
    let router = axum::Router::new()
        .route("/listen", axum::routing::get(crate::inbox::listen))
        .with_state(shared.clone())
        .route_service("/mcp", service);
    if let Err(e) = axum::serve(listener, router).await {
        *shared.mcp.lock().unwrap() = McpStatus::Failed(e.to_string());
        shared.repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "447700900123";
    const B: &str = "447700900456@s.whatsapp.net";

    #[test]
    fn international_forms_match() {
        let want = format!("{A}@s.whatsapp.net");
        for input in ["+44 7700 900123", "00447700900123", A, want.as_str()] {
            assert_eq!(parse_jid(input).unwrap().to_non_ad_string(), want, "{input}");
        }
    }

    #[test]
    fn only_the_chosen_number_passes() {
        let a = format!("{A}@s.whatsapp.net");
        assert!(check_recipient(None, &a, &[]).is_err());
        assert!(check_recipient(Some(A), &a, &[]).is_ok());
        assert!(check_recipient(Some(A), B, &[]).is_err());
        assert!(check_recipient(Some(A), "123-456@g.us", &[]).is_err());
        assert!(check_recipient(Some(A), "99@lid", &[]).is_err());
        assert!(check_recipient(Some(A), "99@lid", &[a]).is_ok());
        assert!(check_recipient(Some(A), "99@lid", &[B.into()]).is_err());
    }
}
