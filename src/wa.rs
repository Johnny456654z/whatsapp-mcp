//! WhatsApp connection: owns the Bot, turns its events into app status,
//! and saves every message into the local store.

use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use tracing::{info, warn};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust::waproto::whatsapp::device_props::PlatformType;

use crate::config;
use crate::inbox::{self, Inbox};
use crate::store::{NewMessage, Store, change};

/// What the status light shows.
#[derive(Debug, Clone, PartialEq)]
pub enum WaStatus {
    /// No linked phone yet: red, click the icon to get a QR code.
    NotLinked,
    /// Building the client / opening the socket: yellow.
    Starting,
    /// A QR code is on screen waiting for the phone: yellow.
    WaitingForScan,
    /// Linked, (re)connecting: yellow.
    Connecting,
    /// Online and usable: green (when MCP is also up).
    Connected,
    /// Linked, but switched off with the big button: red, click to reconnect.
    Paused,
    /// Something needs attention: red.
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum McpStatus {
    Starting,
    Listening(u16),
    Failed(String),
}

pub enum Command {
    /// Connect (pairing with a QR code if not linked yet).
    Start,
    /// Disconnect but stay linked (the big button while connected).
    Pause,
    /// Unlink this device from the phone and forget the session.
    Logout,
    /// Flush keys and stop, then signal done.
    Shutdown(tokio::sync::oneshot::Sender<()>),
    /// Internal: the session ended (logged out / QR expired); wipe it.
    Reset(String),
}

pub struct Shared {
    pub status: Mutex<WaStatus>,
    pub qr: Mutex<Option<String>>,
    pub client: Mutex<Option<Arc<Client>>>,
    pub me: Mutex<Option<String>>,
    pub mcp: Mutex<McpStatus>,
    pub update_info: Mutex<String>,
    /// The one number the tools may send to. Loaded at start and changed only
    /// by the window, never by a tool.
    pub recipient: Mutex<Option<String>>,
    pub store: Arc<Store>,
    pub inbox: Inbox,
    pub cmd: mpsc::UnboundedSender<Command>,
}

impl Shared {
    pub fn new(store: Arc<Store>, cmd: mpsc::UnboundedSender<Command>) -> Self {
        Self {
            status: Mutex::new(WaStatus::NotLinked),
            qr: Mutex::new(None),
            client: Mutex::new(None),
            me: Mutex::new(None),
            mcp: Mutex::new(McpStatus::Starting),
            update_info: Mutex::new(String::new()),
            recipient: Mutex::new(config::Config::load().recipient.filter(|d| crate::phone::is_valid(d))),
            inbox: Inbox::open(store.clone()),
            store,
            cmd,
        }
    }

    pub fn repaint(&self) {
        crate::tray::wake();
    }

    pub fn set_status(&self, s: WaStatus) {
        *self.status.lock().unwrap() = s;
        self.repaint();
    }

    pub fn status(&self) -> WaStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn set_qr(&self, qr: Option<String>) {
        *self.qr.lock().unwrap() = qr;
        self.repaint();
    }

    pub fn client(&self) -> Option<Arc<Client>> {
        self.client.lock().unwrap().clone()
    }

    pub fn recipient(&self) -> Option<String> {
        self.recipient.lock().unwrap().clone()
    }

    /// Saves first: the lock only changes if it will still hold after a restart.
    pub fn set_recipient(&self, number: Option<String>) -> std::io::Result<()> {
        let mut current = self.recipient.lock().unwrap();
        let mut cfg = config::Config::load();
        cfg.recipient = number.clone();
        cfg.save()?;
        if *current != number {
            self.inbox.clear();
        }
        *current = number;
        Ok(())
    }

    /// Turns sending off until a number is chosen again, even if that can't be saved.
    pub fn forget_recipient(&self) {
        if let Err(e) = self.set_recipient(None) {
            warn!("config not saved: {e}");
            *self.recipient.lock().unwrap() = None;
            self.inbox.clear();
        }
        self.repaint();
    }

    pub fn send(&self, c: Command) {
        let _ = self.cmd.send(c);
    }
}

fn linked_flag() -> std::path::PathBuf {
    config::data_dir().join("linked.flag")
}

pub fn is_linked() -> bool {
    linked_flag().exists()
}

/// Runs for the life of the app: starts, stops and resets the Bot on command.
pub async fn supervisor(shared: Arc<Shared>, mut rx: mpsc::UnboundedReceiver<Command>) {
    let mut handle: Option<BotHandle> = None;

    // Reconnect automatically when a phone was linked before.
    if is_linked() {
        shared.send(Command::Start);
    }

    while let Some(cmd) = rx.recv().await {
        match cmd {
            Command::Start => {
                let busy = matches!(
                    shared.status(),
                    WaStatus::Starting | WaStatus::WaitingForScan | WaStatus::Connecting | WaStatus::Connected
                );
                if handle.is_some() && busy {
                    continue;
                }
                // A finished or failed bot: release it before building a new one.
                stop(&shared, &mut handle).await;
                shared.set_status(WaStatus::Starting);
                match build_bot(shared.clone()).await {
                    Ok(bot) => {
                        *shared.client.lock().unwrap() = Some(bot.client());
                        handle = Some(bot.spawn());
                    }
                    Err(e) => shared.set_status(WaStatus::Error(format!("Could not start: {e}"))),
                }
            }
            Command::Pause => {
                stop(&shared, &mut handle).await;
                shared.set_status(if is_linked() { WaStatus::Paused } else { WaStatus::NotLinked });
            }
            Command::Logout => {
                if let Some(client) = shared.client() {
                    let report = client.logout().await;
                    info!("logout: {report:?}");
                }
                stop(&shared, &mut handle).await;
                reset_session(&shared, None);
            }
            Command::Reset(reason) => {
                stop(&shared, &mut handle).await;
                reset_session(&shared, Some(reason));
            }
            Command::Shutdown(done) => {
                stop(&shared, &mut handle).await;
                let _ = done.send(());
                break;
            }
        }
    }
}

async fn stop(shared: &Shared, handle: &mut Option<BotHandle>) {
    if let Some(h) = handle.take() {
        let report = h.shutdown().await;
        info!("bot shutdown: {report:?}");
    }
    *shared.client.lock().unwrap() = None;
    shared.set_qr(None);
}

fn reset_session(shared: &Shared, reason: Option<String>) {
    config::wipe_session();
    let _ = std::fs::remove_file(linked_flag());
    *shared.me.lock().unwrap() = None;
    shared.set_status(match reason {
        Some(r) => WaStatus::Error(r),
        None => WaStatus::NotLinked,
    });
}

async fn build_bot(shared: Arc<Shared>) -> anyhow::Result<Bot> {
    let path = config::session_db_path();
    let backend = SqliteStore::open(&path.to_string_lossy()).await?;
    let sh = shared.clone();
    let bot = Bot::builder()
        .with_backend(backend)
        // The name in the phone's list of linked devices, taken over when it
        // links. Without a known type the phone just says "Other device".
        .with_device_props(
            DevicePropsOverride::new().with_os(config::APP_NAME).with_platform_type(PlatformType::DESKTOP),
        )
        .on_event(move |event, client| {
            let sh = sh.clone();
            async move { handle_event(&sh, event, client).await }
        })
        .build()
        .await?;
    Ok(bot)
}

async fn handle_event(shared: &Arc<Shared>, event: Arc<Event>, client: Arc<Client>) {
    match &*event {
        Event::PairingQrCode(q) => {
            shared.set_qr(Some(q.code.clone()));
            shared.set_status(WaStatus::WaitingForScan);
        }
        Event::PairSuccess(_) => {
            // Every newly linked phone gets asked for its number, however the
            // last link ended.
            shared.forget_recipient();
            shared.set_qr(None);
            shared.set_status(WaStatus::Connecting);
        }
        Event::PairError(e) => {
            warn!("pair error: {e:?}");
            shared.send(Command::Reset("Linking failed. Click to try again.".into()));
        }
        Event::PairingQrCodesExhausted(_) => {
            shared.send(Command::Reset("QR code expired. Click to get a new one.".into()));
        }
        Event::Connected(_) => {
            shared.set_qr(None);
            let _ = std::fs::write(linked_flag(), b"");
            let me = client.pn().map(|j| j.to_non_ad_string());
            if let Some(me) = &me {
                crate::phone::set_home_from(me.split('@').next().unwrap_or(""));
            }
            *shared.me.lock().unwrap() = me;
            shared.set_status(WaStatus::Connected);
            // Give group chats their names.
            let sh = shared.clone();
            tokio::spawn(async move {
                if let Ok(groups) = client.groups().list_participating().await {
                    for g in groups {
                        sh.store.upsert_chat(&g.id.to_string(), g.subject.as_deref(), None, None, None);
                    }
                }
            });
        }
        Event::Disconnected(_) => {
            if shared.status() == WaStatus::Connected {
                shared.set_status(WaStatus::Connecting);
            }
        }
        Event::LoggedOut(_) => {
            shared.send(Command::Reset("Logged out from the phone. Click to link again.".into()));
        }
        Event::StreamReplaced(_) => {
            shared.set_status(WaStatus::Error(
                "Another WhatsApp Web session replaced this one.".into(),
            ));
        }
        Event::TemporaryBan(b) => {
            shared.set_status(WaStatus::Error(format!("Temporarily banned by WhatsApp: {b:?}")));
        }
        Event::ClientOutdated(_) => {
            shared.set_status(WaStatus::Error(
                "WhatsApp says this client is outdated. An app update is needed.".into(),
            ));
        }
        Event::ConnectFailure(f) => {
            warn!("connect failure: {f:?}");
        }
        Event::Messages(batch) => {
            for m in batch.iter() {
                save_inbound(&shared.store, &m.message, &m.info);
                let phone = inbox::phone_behind(&client, &m.info).await;
                inbox::note(shared, &m.message, &m.info, phone);
            }
        }
        Event::HistorySync(_) => {
            let store = shared.store.clone();
            let ev = event.clone();
            tokio::task::spawn_blocking(move || {
                if let Event::HistorySync(lazy) = &*ev
                    && let Some(hs) = lazy.get()
                {
                    save_history(&store, hs);
                }
            });
        }
        Event::ContactUpdate(c) => {
            shared.store.upsert_contact(
                &c.jid.to_string(),
                c.action.full_name.as_deref().or(c.action.first_name.as_deref()),
                None,
                c.action.lid_jid.as_deref().or(c.action.pn_jid.as_deref()),
            );
        }
        Event::ArchiveUpdate(a) => {
            shared.store.set_archived(&a.jid.to_string(), a.action.archived.unwrap_or(false));
        }
        _ => {}
    }
}

pub fn save_inbound(store: &Store, message: &wa::Message, info: &MessageInfo) {
    let src = &info.source;
    let chat = src.chat.to_non_ad_string();
    let sender = src.sender.to_non_ad_string();
    let sender_alt = src.sender_alt.as_ref().map(|j| j.to_non_ad_string());
    if let Some(change) = change(message) {
        let mut who = store.linked_jids(&sender);
        who.extend(sender_alt);
        who.push(sender);
        store.apply(&change, &who, src.is_from_me);
        return;
    }
    store.insert_message(&NewMessage {
        chat_jid: &chat,
        id: info.id.as_str(),
        sender: &sender,
        sender_alt: sender_alt.as_deref(),
        from_me: src.is_from_me,
        ts: info.timestamp.as_secs(),
        push_name: Some(info.push_name.as_str()),
        message,
    });
}

fn save_history(store: &Store, hs: &wa::HistorySync) {
    for p in &hs.pushnames {
        if let Some(id) = &p.id {
            store.upsert_contact(id, None, p.pushname.as_deref(), None);
        }
    }
    for m in &hs.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (&m.pn_jid, &m.lid_jid) {
            store.upsert_contact(lid, None, None, Some(pn));
        }
    }
    for conv in &hs.conversations {
        let chat = conv.id.as_str();
        store.upsert_chat(
            chat,
            conv.name.as_deref(),
            conv.conversation_timestamp.or(conv.last_msg_timestamp).map(|t| t as i64),
            conv.unread_count.map(i64::from),
            conv.archived,
        );
        for hm in &conv.messages {
            let Some(w) = hm.message.as_option() else { continue };
            let Some(msg) = w.message.as_option() else { continue };
            let key = &w.key;
            let Some(id) = key.id.as_deref() else { continue };
            let from_me = key.from_me.unwrap_or(false);
            let sender = if from_me {
                "me".to_string()
            } else {
                w.participant
                    .clone()
                    .or_else(|| key.participant.clone())
                    .unwrap_or_else(|| chat.to_string())
            };
            store.insert_message(&NewMessage {
                chat_jid: chat,
                id,
                sender: &sender,
                sender_alt: None,
                from_me,
                ts: w.message_timestamp.unwrap_or(0) as i64,
                push_name: w.push_name.as_deref(),
                message: msg,
            });
        }
    }
}
