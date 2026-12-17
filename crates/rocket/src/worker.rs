//! Network worker: its own thread with a current-thread tokio runtime. The UI sends `Cmd`,
//! the worker answers with `Event` and calls `wake()` after each one.
//! The worker is the only writer of `state.json` and the keyring.

use std::collections::HashSet;
use std::sync::{Arc, mpsc};
use std::time::Duration;

mod alerts;
mod watch;
use watch::{Listener, Signal, Topic};
mod profile;
mod users;
use crate::activity::{ActivityRow, RequestKey, Source};
use locket_api::{ApiConfig, Client, Conversation, Cursor, Error, Friend, Message, Moment, User};
use profile::Query;
use tokio::sync::mpsc as tmpsc;
use tokio::time::{Instant, sleep_until};

use crate::config::Config;
use crate::photo_export::{self, Action, PhotoTarget, Session};
use crate::state::{Backoff, Persisted, prune_seen};
use crate::{images, log, secrets};

#[allow(dead_code)] // Logout, React, Send, MarkRead, chat commands: wired in Tasks 9–11
pub enum Cmd {
    Notifications(Option<RequestKey>, Vec<String>),
    QuickReply(RequestKey, String, String),
    Post(RequestKey, locket_api::upload::Photo),
    ReloadPhotos,
    Profile(RequestKey),
    ProfilePage(RequestKey, Option<Cursor>),
    WidgetHistory(RequestKey, String),
    Activity(RequestKey, Source, Option<i64>),
    ActivityUsers(RequestKey, Vec<String>),
    SaveName(RequestKey, String, String),
    Login {
        id: String,
        password: String,
    },
    Logout,
    Export {
        target: PhotoTarget,
        action: Action,
        session: Session,
    },
    PopupOpen(bool),
    ChatTab(bool),
    OpenConversation(Option<String>),
    LoadMore,
    Viewed(String),
    React {
        moment: Moment,
        emoji: String,
    },
    Send {
        receiver: String,
        text: String,
        moment_uid: Option<String>,
    },
    MarkRead(String),
    /// Show only this friend's moments (`None`: everyone).
    Filter(Option<String>),
    /// Stealth mode changed in settings.
    Stealth(bool),
    Refresh,
}

pub enum Event {
    Social(RequestKey, String, Option<(String, String)>),
    ReplyFailed(RequestKey),
    Posted(RequestKey, Result<(), locket_api::upload::Failure>),
    Profile(RequestKey, Option<User>, bool),
    UsersLimited(Session, u64),
    ProfilePage(RequestKey, Option<(Vec<Moment>, Option<Cursor>)>),
    WidgetHistory(RequestKey, Option<Vec<Moment>>),
    Activity(RequestKey, Source, Option<Vec<ActivityRow>>),
    SavedName(RequestKey, bool, Option<User>),
    NeedLogin(Option<String>),
    Exported {
        session: Session,
        result: Result<String, &'static str>,
    },
    LoggedIn {
        session: Session,
        uid: String,
    },
    Moments {
        items: Vec<Moment>,
        more: bool,
    },
    Deleted(HashSet<String>),
    Friends(Vec<Friend>),
    /// The whole loaded history of `author`, while that friend filter is on.
    FilteredMoments {
        author: String,
        items: Vec<Moment>,
        more: bool,
    },
    /// A request for `author`'s history failed; the UI stops waiting and offers a retry.
    FilterFailed {
        author: String,
    },
    /// Last successful profile fetch (Unix seconds) and user, including restored entries.
    Users(Session, Vec<(u64, User)>),
    Conversations(Vec<Conversation>),
    Messages {
        conversation: String,
        items: Vec<Message>,
    },
    ImageReady {
        session: Session,
        url: String,
        side: u32,
        profile_at: u64,
        bitmap: images::Decoded,
    },
    ImageFailed {
        session: Session,
        url: String,
        side: u32,
    },
    /// A prefetched photo is now in the disk cache.
    Cached {
        session: Session,
        url: String,
    },
    Online(bool),
    Error(String),
    /// A reply did not go out; the UI puts the text back to resend.
    SendFailed {
        text: String,
    },
}

#[derive(Clone)]
struct Out {
    tx: mpsc::Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Out {
    fn send(&self, e: Event) {
        if self.tx.send(e).is_ok() {
            (self.wake)();
        }
    }
}

/// Starts the network thread: the poll worker and, beside it, the image service. Returns the
/// command channel and the image channel (each message replaces the wanted image list).
pub fn spawn(
    cfg: Config,
    tx: mpsc::Sender<Event>,
    wake: impl Fn() + Send + Sync + 'static,
) -> (
    tmpsc::UnboundedSender<Cmd>,
    tmpsc::UnboundedSender<images::Batch>,
) {
    let (cmd_tx, cmd_rx) = tmpsc::unbounded_channel();
    let (img_tx, img_rx) = tmpsc::unbounded_channel();
    let out = Out {
        tx,
        wake: Arc::new(wake),
    };
    std::thread::Builder::new()
        .name("rocket-net".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            let http = reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("http client");
            let images_out = out.clone();
            rt.spawn(images::serve(img_rx, http.clone(), move |e| {
                images_out.send(e)
            }));
            rt.block_on(Worker::new(cfg, out, http).run(cmd_rx));
        })
        .expect("spawn network thread");
    (cmd_tx, img_tx)
}

const USERS_BATCH: usize = 10;

async fn deadline(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn receive(slot: &mut Option<Listener>) -> Signal {
    let Some(listener) = slot else {
        return std::future::pending().await;
    };
    if let Some(signal) = listener.next().await {
        return signal;
    }
    *slot = None;
    Signal::Offline
}

#[derive(Default)]
struct ChatWatch {
    listener: Option<Listener>,
    poll: Option<Instant>,
    live: bool,
}

impl ChatWatch {
    fn start(listener: Listener) -> Self {
        // Allow the initial snapshot a short head start before REST fallback.
        Self {
            listener: Some(listener),
            poll: Some(Instant::now() + Duration::from_secs(3)),
            live: false,
        }
    }

    fn connected(&mut self) {
        self.live = true;
        self.poll = None;
    }

    fn offline(&mut self) {
        self.live = false;
        self.poll.get_or_insert_with(Instant::now);
    }

    fn after_poll(&mut self, seconds: u64) {
        self.poll = (!self.live).then(|| Instant::now() + Duration::from_secs(seconds));
    }
}

struct Worker {
    social: Option<alerts::Social>,
    http: reqwest::Client,
    exports: Session,
    cfg: Config,
    client: Client,
    out: Out,
    st: Persisted,
    saved_refresh: Option<String>,
    moments: Vec<Moment>,
    cursor: Option<Cursor>,
    /// Friend filter and that friend's history, kept apart from the feed so its paging stays intact.
    filter: Option<String>,
    filtered: Vec<Moment>,
    filtered_cursor: Option<Cursor>,
    /// The friends list has not been fetched since login, or the last try failed.
    friends_pending: bool,
    /// False until the first full feed fetch; until then a 304 still fetches history.
    loaded: bool,
    users: Option<tmpsc::UnboundedSender<users::Request>>,
    online: bool,
    feed_backoff: Backoff,
    chat_tab: bool,
    open_conv: Option<String>,
    listener: Option<Listener>,
    live: bool,
    next_feed: Option<Instant>,
    inbox: ChatWatch,
    thread: ChatWatch,
}

impl Worker {
    fn new(cfg: Config, out: Out, http: reqwest::Client) -> Self {
        let mut api = ApiConfig::new(&cfg.api_key, &cfg.project_id);
        api.ios_bundle_id = (!cfg.ios_bundle_id.is_empty()).then(|| cfg.ios_bundle_id.clone());
        let now = Instant::now();
        Self {
            http,
            exports: Session::new(),
            social: None,
            feed_backoff: Backoff::new(
                Duration::from_secs(cfg.feed_secs),
                Duration::from_secs(cfg.backoff_max_secs),
            ),
            client: Client::new(api),
            out,
            st: Persisted::load(),
            saved_refresh: None,
            moments: Vec::new(),
            cursor: None,
            filter: None,
            filtered: Vec::new(),
            filtered_cursor: None,
            friends_pending: true,
            loaded: false,
            users: None,
            online: true,
            chat_tab: false,
            open_conv: None,
            listener: None,
            live: false,
            next_feed: Some(now),
            inbox: Default::default(),
            thread: Default::default(),
            cfg,
        }
    }

    async fn run(mut self, mut rx: tmpsc::UnboundedReceiver<Cmd>) {
        let stored = self
            .st
            .uid
            .clone()
            .and_then(|u| secrets::load_refresh(&u).map(|t| (u, t)));
        match stored {
            Some((uid, token)) => {
                self.saved_refresh = Some(token.clone());
                self.client.restore(uid.clone(), token);
                self.logged_in(uid);
            }
            None => self.out.send(Event::NeedLogin(None)),
        }
        loop {
            let signed_in = self.client.session().is_some();
            let chat_open = self.open_conv.is_some();
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    Some(c) => self.handle(c).await,
                    None => return,
                },
                signal = receive(&mut self.listener) => self.feed_signal(signal),
                signal = receive(&mut self.inbox.listener) => self.inbox_signal(signal),
                signal = receive(&mut self.thread.listener) => self.thread_signal(signal),
                _ = deadline(self.next_feed), if signed_in => self.feed().await,
                _ = deadline(self.inbox.poll), if signed_in => self.convs().await,
                _ = deadline(self.thread.poll), if signed_in && chat_open => self.msgs().await,
            }
            self.persist_refresh();
        }
    }

    /// Refresh tokens can rotate on refresh; keep the keyring copy current.
    fn persist_refresh(&mut self) {
        if let Some(s) = self.client.session()
            && self.saved_refresh.as_deref() != Some(s.refresh_token.as_str())
        {
            secrets::save_refresh(&s.uid, &s.refresh_token);
            self.saved_refresh = Some(s.refresh_token);
        }
    }

    async fn handle(&mut self, cmd: Cmd) {
        let now = Instant::now();
        match cmd {
            Cmd::Notifications(key, ids) => {
                self.social = None;
                if let Some(key) = key
                    && self.exports.same(&key.session)
                    && key.active()
                {
                    self.social = Some(alerts::Social::start(
                        self.client.clone(),
                        self.out.clone(),
                        key,
                    ));
                    if let Some(s) = &self.social {
                        s.set(ids);
                    }
                }
            }
            Cmd::QuickReply(key, receiver, text) => {
                if self.exports.same(&key.session) && key.active() {
                    if let Err(e) = self.client.send_message(&receiver, &text, None).await {
                        self.out.send(Event::ReplyFailed(key));
                        self.fail(e);
                    } else {
                        self.refresh_after_send(now);
                    }
                }
            }
            Cmd::ReloadPhotos => {
                self.loaded = false;
                self.next_feed = Some(now);
            }
            Cmd::Post(k, photo) => {
                if self.exports.same(&k.session) && k.active() {
                    let client = self.client.clone();
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        let result = tokio::time::timeout(
                            Duration::from_secs(60),
                            client.post_photo(photo, || k.active()),
                        )
                        .await
                        .unwrap_or(Err(locket_api::upload::Failure::Unknown));
                        out.send(Event::Posted(k, result));
                    });
                }
            }
            Cmd::Profile(k) => self.profile_request(k, Query::User),
            Cmd::ProfilePage(k, c) => self.profile_request(k, Query::Page(c)),
            Cmd::WidgetHistory(k, author) => self.profile_request(k, Query::Widget(author)),
            Cmd::Activity(k, s, ms) => self.profile_request(k, Query::Activity(s, ms)),
            Cmd::ActivityUsers(k, ids) => {
                if self.exports.same(&k.session)
                    && k.active()
                    && let Some(tx) = &self.users
                {
                    let _ = tx.send(users::Request::Lookup(ids, Some(k)));
                }
            }
            Cmd::SaveName(k, f, l) => self.profile_request(k, Query::Save(f, l)),
            Cmd::Login { id, password } => self.login(&id, &password).await,
            Cmd::Export {
                target,
                action,
                session,
            } => {
                if self.exports.same(&session) && session.is_active() {
                    let http = self.http.clone();
                    let out = self.out.clone();
                    tokio::spawn(async move {
                        let result = photo_export::run(http, target, action, session.clone()).await;
                        out.send(Event::Exported { session, result });
                    });
                }
            }
            Cmd::Logout => self.logout(None),
            Cmd::PopupOpen(open) => {
                if open && !self.live {
                    self.next_feed = Some(now);
                }
            }
            Cmd::ChatTab(open) => {
                self.chat_tab = open;
                if open && !self.inbox.live {
                    self.inbox.poll = Some(now);
                }
            }
            Cmd::OpenConversation(c) => {
                self.thread = match (&c, self.client.session()) {
                    (Some(id), Some(session)) => ChatWatch::start(Listener::start(
                        self.client.clone(),
                        &self.cfg.project_id,
                        session.uid,
                        Topic::Messages(id.clone()),
                    )),
                    _ => ChatWatch::default(),
                };
                self.open_conv = c;
            }
            Cmd::Filter(f) => {
                self.filter = f;
                self.filtered.clear();
                self.filtered_cursor = None;
                if self.filter.is_some()
                    && let Err(e) = self.load_filtered_first().await
                {
                    self.filter_failed(e);
                }
            }
            Cmd::LoadMore => {
                if let Err(e) = self.load_more().await {
                    self.filter_failed(e);
                }
            }
            Cmd::Viewed(uid) => {
                if self.st.seen.insert(uid.clone()) {
                    self.st.save();
                    if !self.cfg.stealth {
                        let c = self.client.clone();
                        tokio::spawn(async move {
                            if c.mark_viewed(&uid).await.is_err() {
                                log::line("markMomentAsViewed failed");
                            }
                        });
                    }
                }
            }
            Cmd::React { moment, emoji } => {
                if let Err(e) = self.client.react(&moment, &emoji).await {
                    self.fail(e);
                }
            }
            Cmd::Send {
                receiver,
                text,
                moment_uid,
            } => {
                match self
                    .client
                    .send_message(&receiver, &text, moment_uid.as_deref())
                    .await
                {
                    Ok(()) => self.refresh_after_send(now),
                    Err(e) => {
                        self.out.send(Event::SendFailed { text });
                        self.fail(e);
                    }
                }
            }
            Cmd::MarkRead(conv) => {
                if !self.cfg.stealth
                    && let Err(e) = self.client.mark_read(&conv).await
                {
                    self.fail(e);
                }
            }
            Cmd::Refresh => {
                self.next_feed = Some(now);
                self.inbox.poll = Some(now);
                if self.open_conv.is_some() {
                    self.thread.poll = Some(now);
                }
            }
            Cmd::Stealth(on) => self.cfg.stealth = on,
        }
    }

    fn refresh_after_send(&mut self, now: Instant) {
        if !self.thread.live && self.open_conv.is_some() {
            self.thread.poll = Some(now);
        }
        if !self.inbox.live {
            self.inbox.poll = Some(now);
        }
    }

    async fn login(&mut self, id: &str, password: &str) {
        let r = if id.starts_with('+') {
            self.client.sign_in_phone(id, password).await
        } else {
            self.client.sign_in_email(id, password).await
        };
        match r {
            Ok(s) => {
                log::line("signed in");
                if self.st.uid.as_deref() != Some(s.uid.as_str()) {
                    self.st = Persisted {
                        uid: Some(s.uid.clone()),
                        ..Persisted::default()
                    };
                }
                self.st.sync_token = None;
                self.st.save();
                self.reset_sync();
                let now = Instant::now();
                self.next_feed = Some(now);
                self.exports.cancel();
                self.exports = Session::new();
                self.logged_in(s.uid);
            }
            Err(Error::Network(_)) => self
                .out
                .send(Event::NeedLogin(Some(tr!("No network connection").into()))),
            Err(e) => self.out.send(Event::NeedLogin(Some(e.to_string()))),
        }
    }

    fn logout(&mut self, msg: Option<&str>) {
        self.exports.cancel();
        if let Some(uid) = self.st.uid.take() {
            secrets::clear(&uid);
        }
        self.client.sign_out();
        // Pending readers own the previous login's token slot.
        let mut api = ApiConfig::new(&self.cfg.api_key, &self.cfg.project_id);
        api.ios_bundle_id =
            (!self.cfg.ios_bundle_id.is_empty()).then(|| self.cfg.ios_bundle_id.clone());
        self.client = Client::new(api);
        self.saved_refresh = None;
        self.st = Persisted::default();
        self.st.save();
        self.reset_sync();
        self.out.send(Event::NeedLogin(msg.map(Into::into)));
    }

    fn reset_sync(&mut self) {
        self.social = None;
        self.inbox = Default::default();
        self.thread = Default::default();
        self.open_conv = None;
        self.chat_tab = false;
        self.listener = None;
        self.live = false;
        self.moments.clear();
        self.cursor = None;
        self.filter = None;
        self.filtered.clear();
        self.filtered_cursor = None;
        self.loaded = false;
        self.users = None;
        self.friends_pending = true;
        self.feed_backoff.ok();
    }

    /// Like `fail`, and while a friend filter is on, tells the UI that friend's request is over.
    fn filter_failed(&mut self, e: Error) {
        if let Some(author) = self.filter.clone() {
            self.out.send(Event::FilterFailed { author });
        }
        self.fail(e);
    }

    fn ok(&mut self) {
        if !self.online {
            self.online = true;
            self.out.send(Event::Online(true));
        }
    }

    /// Routes an error to the UI. Raw network errors are not logged: their text holds the request URL.
    fn fail(&mut self, e: Error) {
        match e {
            Error::SessionExpired => {
                log::line("session expired");
                self.logout(Some(tr!("Session expired")));
            }
            Error::Network(_) => {
                log::line("network error");
                if self.online {
                    self.online = false;
                    self.out.send(Event::Online(false));
                }
            }
            Error::Server { message, .. } => {
                log::line(&format!("server error: {message}"));
                self.out.send(Event::Error(message));
            }
            Error::Decode(m) => {
                log::line(&format!("unexpected response: {m}"));
                self.out.send(Event::Error(tr_format!(
                    "Unexpected server response: {m}",
                    "Phản hồi lạ từ server: {m}"
                )));
            }
        }
    }

    fn feed_signal(&mut self, signal: Signal) {
        let now = Instant::now();
        match signal {
            Signal::Offline => {
                if self.live {
                    log::line("feed: polling fallback");
                    self.live = false;
                    self.next_feed.get_or_insert(now);
                }
                return;
            }
            Signal::Current(head) => {
                self.live = true;
                log::line("feed: listen current");
                if self.loaded && head.as_deref() == self.moments.first().map(|m| m.uid.as_str()) {
                    if !self.friends_pending && self.next_feed.is_some_and(|t| t > now) {
                        self.next_feed = None;
                    }
                    return;
                }
            }
            Signal::Changed => {}
            _ => unreachable!("chat snapshot on feed listener"),
        }
        // A callable 304 can race a history update. Require a successful full
        // page before suppressing fallback again, including after a failed fetch.
        self.loaded = false;
        self.next_feed = Some(now);
    }

    async fn feed(&mut self) {
        let wait = match self.feed_once().await {
            Ok(()) => {
                self.ok();
                let base = self.feed_backoff.ok();
                (!self.live || self.friends_pending).then_some(base)
            }
            Err(e) => {
                self.fail(e);
                self.loaded = false;
                Some(self.feed_backoff.fail())
            }
        };
        self.next_feed = wait.map(|delay| Instant::now() + delay);
    }

    async fn feed_once(&mut self) -> locket_api::Result<()> {
        let latest = self
            .client
            .latest_moment(self.st.sync_token.as_deref())
            .await?;
        if self.loaded && latest.status == Some(304) {
            // A friends list that failed earlier is retried even when the feed did not change.
            if self.friends_pending {
                let users = self.sync_friends().await?;
                self.fetch_users(users);
            }
            return Ok(());
        }
        if let Some(m) = latest.moments.first() {
            self.st.sync_token = Some(m.uid.clone());
        }
        let (page, cursor) = self.client.history_page(None, None).await?;
        let deleted: HashSet<String> = self
            .client
            .deleted_moment_ids()
            .await?
            .into_iter()
            .collect();
        let mut fresh = page;
        for m in latest.moments {
            if !fresh.iter().any(|item| item.uid == m.uid) {
                fresh.push(m);
            }
        }
        fresh.sort_by_key(|m| std::cmp::Reverse(m.date_ms));
        let filtered_stale = self
            .filter
            .as_deref()
            .is_some_and(|f| fresh.iter().any(|m| m.user == f));
        merge_first_page(&mut self.moments, &mut self.cursor, fresh, cursor);
        self.loaded = true;
        prune_seen(
            &mut self.st.seen,
            self.moments.iter().chain(self.filtered.iter()),
        );
        self.st.save();
        self.send_moments();
        if let Some(s) = &self.social
            && let Some(me) = &self.st.uid
        {
            s.update(&self.moments, me, &deleted);
        }
        self.out.send(Event::Deleted(deleted));
        let mut users: Vec<String> = self.moments.iter().map(|m| m.user.clone()).collect();
        // Friends change rarely: asked again only when the feed changed, or after a failure.
        users.extend(self.sync_friends().await?);
        if filtered_stale {
            self.load_filtered_first().await?;
        }
        self.fetch_users(users);
        Ok(())
    }

    /// Fetches the friends list and sends it; returns their uids for `fetch_users`. A failure is
    /// logged and leaves `friends_pending` set so the next poll tries again.
    async fn sync_friends(&mut self) -> locket_api::Result<Vec<String>> {
        match self.client.friends().await {
            Ok(friends) => {
                self.friends_pending = false;
                let uids = friends.iter().map(|f| f.uid.clone()).collect();
                self.out.send(Event::Friends(friends));
                Ok(uids)
            }
            Err(Error::SessionExpired) => Err(Error::SessionExpired),
            Err(_) => {
                log::line("friends list failed");
                self.friends_pending = true;
                Ok(Vec::new())
            }
        }
    }

    /// First page of the filtered friend's history, merged like the feed's first page.
    async fn load_filtered_first(&mut self) -> locket_api::Result<()> {
        let Some(author) = self.filter.clone() else {
            return Ok(());
        };
        let (page, cursor) = self.client.history_page(None, Some(&author)).await?;
        merge_first_page(&mut self.filtered, &mut self.filtered_cursor, page, cursor);
        self.send_filtered();
        let users = vec![author];
        self.fetch_users(users);
        Ok(())
    }

    fn send_filtered(&self) {
        if let Some(author) = &self.filter {
            self.out.send(Event::FilteredMoments {
                author: author.clone(),
                items: self.filtered.clone(),
                more: self.filtered_cursor.is_some(),
            });
        }
    }

    async fn load_more(&mut self) -> locket_api::Result<()> {
        if let Some(author) = self.filter.clone() {
            let Some(c) = self.filtered_cursor.clone() else {
                return Ok(());
            };
            let (page, cursor) = self.client.history_page(Some(&c), Some(&author)).await?;
            self.filtered.extend(page);
            self.filtered_cursor = cursor;
            self.send_filtered();
            return Ok(());
        }
        let Some(c) = self.cursor.clone() else {
            return Ok(());
        };
        let (page, cursor) = self.client.history_page(Some(&c), None).await?;
        let users: Vec<String> = page.iter().map(|m| m.user.clone()).collect();
        self.moments.extend(page);
        self.cursor = cursor;
        self.send_moments();
        self.fetch_users(users);
        Ok(())
    }

    fn send_moments(&self) {
        self.out.send(Event::Moments {
            items: self.moments.clone(),
            more: self.cursor.is_some(),
        });
    }

    fn logged_in(&mut self, uid: String) {
        self.listener = Some(Listener::start(
            self.client.clone(),
            &self.cfg.project_id,
            uid.clone(),
            Topic::Feed,
        ));
        self.inbox = ChatWatch::start(Listener::start(
            self.client.clone(),
            &self.cfg.project_id,
            uid.clone(),
            Topic::Conversations,
        ));
        self.out.send(Event::LoggedIn {
            uid: uid.clone(),
            session: self.exports.clone(),
        });
        self.users = Some(users::start(
            &crate::config::data_dir(),
            uid,
            self.exports.clone(),
            self.client.clone(),
            self.out.clone(),
        ));
    }

    fn fetch_users(&self, ids: Vec<String>) {
        if let Some(tx) = &self.users {
            let _ = tx.send(users::Request::Lookup(ids, None));
        }
    }

    fn send_conversations(&mut self, c: Vec<Conversation>) {
        self.ok();
        let members = c.iter().flat_map(|c| c.members.iter().cloned()).collect();
        self.out.send(Event::Conversations(c));
        self.fetch_users(members);
    }

    fn inbox_signal(&mut self, signal: Signal) {
        match signal {
            Signal::Offline => self.inbox.offline(),
            Signal::Conversations(items) => {
                self.inbox.connected();
                self.send_conversations(items);
            }
            _ => unreachable!("unexpected inbox event"),
        }
    }

    fn thread_signal(&mut self, signal: Signal) {
        match signal {
            Signal::Offline => self.thread.offline(),
            Signal::Messages(items) => {
                if let Some(conversation) = self.open_conv.clone() {
                    self.thread.connected();
                    self.ok();
                    self.out.send(Event::Messages {
                        conversation,
                        items,
                    });
                }
            }
            _ => unreachable!("unexpected thread event"),
        }
    }

    async fn convs(&mut self) {
        match self.client.conversations().await {
            Ok(c) => self.send_conversations(c),
            Err(e) => self.fail(e),
        }
        let secs = if self.chat_tab {
            self.cfg.convs_open_secs
        } else {
            self.cfg.convs_idle_secs
        };
        self.inbox.after_poll(secs);
    }

    async fn msgs(&mut self) {
        if let Some(id) = self.open_conv.clone() {
            match self.client.messages(&id).await {
                Ok(items) => {
                    self.ok();
                    self.out.send(Event::Messages {
                        conversation: id,
                        items,
                    });
                }
                Err(e) => self.fail(e),
            }
        }
        self.thread.after_poll(self.cfg.messages_secs);
    }
}

/// Puts a freshly fetched first page into `list`. While only the first page is loaded it is
/// replaced (with its cursor); once older pages were loaded, their items and cursor are kept and
/// only moments not already there go on top.
fn merge_first_page(
    list: &mut Vec<Moment>,
    cursor: &mut Option<Cursor>,
    fresh: Vec<Moment>,
    fresh_cursor: Option<Cursor>,
) {
    if list.len() <= fresh.len() {
        *list = fresh;
        *cursor = fresh_cursor;
    } else {
        let have: HashSet<&str> = list.iter().map(|m| m.uid.as_str()).collect();
        let mut new: Vec<Moment> = fresh
            .into_iter()
            .filter(|m| !have.contains(m.uid.as_str()))
            .collect();
        new.append(list);
        *list = new;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn switching_threads_drops_old_events_and_keeps_inbox_live() {
        let (tx, rx) = mpsc::channel();
        let mut w = Worker::new(
            Config::default(),
            Out {
                tx,
                wake: Arc::new(|| {}),
            },
            reqwest::Client::new(),
        );
        // Empty ID token keeps listeners waiting for REST without contacting a backend.
        w.client.restore("test".into(), "fake".into());
        w.inbox_signal(Signal::Conversations(vec![]));
        assert!(matches!(rx.try_recv(), Ok(Event::Conversations(_))));
        w.handle(Cmd::OpenConversation(Some("first".into()))).await;
        w.thread_signal(Signal::Messages(vec![]));
        assert!(
            matches!(rx.try_recv(),Ok(Event::Messages{conversation,..}) if conversation=="first")
        );
        assert!(w.thread.poll.is_none());
        w.thread_signal(Signal::Offline);
        assert!(w.thread.poll.unwrap() <= Instant::now());
        w.thread.after_poll(3);
        assert!(w.thread.poll.unwrap() > Instant::now());
        assert!(w.inbox.live && w.inbox.poll.is_none());
        w.handle(Cmd::OpenConversation(Some("second".into()))).await;
        assert!(!w.thread.live && w.thread.listener.is_some());
        w.thread_signal(Signal::Messages(vec![]));
        assert!(
            matches!(rx.try_recv(),Ok(Event::Messages{conversation,..}) if conversation=="second")
        );
        w.handle(Cmd::OpenConversation(None)).await;
        assert!(w.thread.listener.is_none() && w.thread.poll.is_none());
        w.thread_signal(Signal::Messages(vec![]));
        assert!(rx.try_recv().is_err());
        w.inbox_signal(Signal::Offline);
        assert!(w.inbox.poll.unwrap() <= Instant::now());
        w.inbox_signal(Signal::Conversations(vec![]));
        assert!(w.inbox.poll.is_none());
    }

    #[tokio::test]
    async fn listen_suspends_polling_and_invalidates_even_on_callable_304() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
        let server = MockServer::start().await;
        Mock::given(path("/getLatestMomentV2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"result":{"status":304}})),
            )
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(path(
            "/projects/test/databases/locket/documents/history/user:runQuery",
        ))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
        let (tx, _rx) = mpsc::channel();
        let mut w = Worker::new(
            Config::default(),
            Out {
                tx,
                wake: Arc::new(|| {}),
            },
            reqwest::Client::new(),
        );
        let mut api = ApiConfig::new("test", "test");
        api.functions_base = server.uri();
        api.firestore_base = server.uri();
        w.client = Client::new(api);
        w.client.set_session(locket_api::Session {
            uid: "user".into(),
            id_token: "test".into(),
            refresh_token: String::new(),
            expires_at_ms: i64::MAX,
        });
        w.st = Persisted::default();
        w.moments = vec![m("a")];
        w.loaded = true;
        w.friends_pending = false;
        w.next_feed = Some(Instant::now() + Duration::from_secs(30));
        w.feed_signal(Signal::Current(Some("a".into())));
        assert!(w.next_feed.is_none());
        w.feed_signal(Signal::Offline);
        assert!(w.next_feed.unwrap() <= Instant::now());
        w.feed().await;
        assert!(w.next_feed.unwrap() > Instant::now());
        w.feed_signal(Signal::Current(Some("a".into())));
        assert!(w.next_feed.is_none());
        w.feed_signal(Signal::Changed);
        assert!(!w.loaded);
        w.feed().await;
        assert!(!w.loaded);
        assert!(w.next_feed.unwrap() > Instant::now());
        w.reset_sync();
        assert!(!w.live);
    }

    #[tokio::test]
    async fn profile_shares_feed_lookup_and_throttle() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
        let server = MockServer::start().await;
        Mock::given(path("/fetchUsers"))
            .respond_with(
                ResponseTemplate::new(429)
                    .set_body_json(serde_json::json!({"error":{"message":"Too many requests"}})),
            )
            .mount(&server)
            .await;
        let (tx, rx) = mpsc::channel();
        let mut w = Worker::new(
            Config::default(),
            Out {
                tx,
                wake: Arc::new(|| {}),
            },
            reqwest::Client::new(),
        );
        let mut api = ApiConfig::new("test", "test");
        api.functions_base = server.uri();
        w.client = Client::new(api);
        w.client.set_session(locket_api::Session {
            uid: "owner".into(),
            id_token: "test".into(),
            refresh_token: "test".into(),
            expires_at_ms: i64::MAX,
        });
        w.st.uid = Some("owner".into());
        let dir = tempfile::tempdir().unwrap();
        w.users = Some(users::start(
            dir.path(),
            "owner".into(),
            w.exports.clone(),
            w.client.clone(),
            w.out.clone(),
        ));
        w.fetch_users((0..12).map(|i| i.to_string()).collect());
        let key = RequestKey::new(w.exports.clone(), None);
        w.handle(Cmd::Profile(key)).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(Event::Profile(_, None, true)) = rx.try_recv() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        // No fresh feed event or login is needed to recover a throttled batch.
        tokio::time::pause();
        server.reset().await;
        Mock::given(path("/fetchUsers"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({"result":{"status":200,"data":[{"uid":"owner","first_name":"Mai","last_name":"Trần"}]}})
            ))
            .mount(&server).await;
        tokio::time::advance(Duration::from_secs(55)).await;
        tokio::task::yield_now().await;
        assert!(server.received_requests().await.unwrap().is_empty());
        tokio::time::advance(Duration::from_secs(6)).await;
        tokio::time::resume();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Ok(Event::Users(_, users)) = rx.try_recv()
                    && users
                        .iter()
                        .any(|(_, u)| u.uid == "owner" && u.first_name == "Mai")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    fn m(uid: &str) -> Moment {
        Moment {
            uid: uid.into(),
            user: "u".into(),
            date_ms: 0,
            thumbnail_url: "t".into(),
            video_url: None,
            caption: None,
            group_id: None,
        }
    }

    fn uids(v: &[Moment]) -> Vec<&str> {
        v.iter().map(|m| m.uid.as_str()).collect()
    }

    #[test]
    fn first_page_replaces_then_merges_on_top_of_older_pages() {
        let cur = |n: &str| Cursor {
            date_rfc3339: "d".into(),
            doc_name: n.into(),
        };
        let (mut list, mut cursor) = (Vec::new(), None);
        merge_first_page(
            &mut list,
            &mut cursor,
            vec![m("b"), m("a")],
            Some(cur("p1")),
        );
        assert_eq!(uids(&list), ["b", "a"]);
        list.extend([m("z"), m("y")]); // an older page
        cursor = Some(cur("p2"));
        merge_first_page(
            &mut list,
            &mut cursor,
            vec![m("c"), m("b")],
            Some(cur("p1")),
        );
        assert_eq!(uids(&list), ["c", "b", "a", "z", "y"]);
        assert_eq!(cursor.unwrap().doc_name, "p2");
    }
}
