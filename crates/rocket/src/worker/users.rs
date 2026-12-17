//! One fetchUsers queue per login. All callers share the in-flight request and cooldown.
use super::*;
#[cfg(test)]
mod tests;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const DAY: u64 = 86400;
const MAX_WAIT: u64 = 1800;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) enum Request {
    Lookup(Vec<String>, Option<RequestKey>),
    Profile(RequestKey),
    ReadBack(RequestKey, Option<(String, String)>),
}

enum FetchFailure {
    Limited,
    Rejected,
    Temporary,
}
impl From<Error> for FetchFailure {
    fn from(e: Error) -> Self {
        match e {
            Error::Server { status, message }
                if status == 429 || message.to_ascii_lowercase().contains("too many requests") =>
            {
                Self::Limited
            }
            Error::Server {
                status: 400..=499, ..
            }
            | Error::SessionExpired => Self::Rejected,
            _ => Self::Temporary,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Disk {
    entries: HashMap<String, (u64, User)>,
    retry_at: u64,
    delay: u64,
    refresh_owner: bool,
}

struct Directory {
    owner: String,
    file: PathBuf,
    disk: Disk,
    // None means another feature needs this UID even if the activity drawer closes.
    pending: BTreeMap<String, Option<RequestKey>>,
    missing: HashMap<String, u64>,
    waiting: Vec<Request>,
}

impl Directory {
    fn load(dir: &Path, owner: String, t: u64) -> Self {
        let key: String = owner.bytes().map(|b| format!("{b:02x}")).collect();
        let file = dir.join(format!("users-{key}.json"));
        let mut disk: Disk = std::fs::read(&file)
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default();
        disk.entries
            .retain(|id, (at, u)| id == &u.uid && *at <= t && t - *at < 30 * DAY);
        if disk.retry_at > t + MAX_WAIT || disk.retry_at.saturating_add(DAY) < t {
            disk.retry_at = 0;
            disk.delay = 0;
        }
        Self {
            owner,
            file,
            disk,
            pending: BTreeMap::new(),
            missing: HashMap::new(),
            waiting: Vec::new(),
        }
    }
    fn save(&self) -> std::io::Result<()> {
        let mut f = tempfile::NamedTempFile::new_in(self.file.parent().unwrap())?;
        serde_json::to_writer(f.as_file_mut(), &self.disk)?;
        f.persist(&self.file)?;
        Ok(())
    }
    fn queue(&mut self, id: String, t: u64, scope: Option<RequestKey>) {
        let ttl = if id == self.owner { 300 } else { 6 * 3600 };
        if !id.is_empty()
            && !self
                .disk
                .entries
                .get(&id)
                .is_some_and(|(at, _)| t.saturating_sub(*at) < ttl)
            && !self.missing.get(&id).is_some_and(|until| *until > t)
        {
            // Only one photo is selected at a time. Shared requests always win.
            if !matches!(self.pending.get(&id), Some(None)) {
                self.pending.insert(id, scope);
            }
        }
    }
    fn request(&mut self, req: Request, t: u64, out: &Out) {
        match req {
            Request::Lookup(ids, scope) => {
                if scope.as_ref().is_some_and(|k| !k.active()) {
                    return;
                }
                for id in ids {
                    self.queue(id, t, scope.clone())
                }
            }
            Request::Profile(ref k) if !k.active() => {}
            Request::Profile(_) | Request::ReadBack(..) => {
                if matches!(req, Request::ReadBack(..)) {
                    // A cached name can never confirm a write.
                    self.disk.refresh_owner = true;
                    self.missing.remove(&self.owner);
                }
                if self.disk.refresh_owner
                    && self
                        .missing
                        .get(&self.owner)
                        .is_none_or(|until| *until <= t)
                {
                    self.pending.insert(self.owner.clone(), None);
                } else {
                    self.queue(self.owner.clone(), t, None);
                }
                self.waiting.push(req);
                if self.disk.retry_at > t || !self.pending.contains_key(&self.owner) {
                    self.reply(out, None, t);
                }
            }
        }
    }
    fn reply(&mut self, out: &Out, fresh: Option<&User>, t: u64) {
        for request in self.waiting.drain(..) {
            match request {
                Request::Profile(k) if k.active() => out.send(Event::Profile(
                    k,
                    self.disk.entries.get(&self.owner).map(|(_, u)| u.clone()),
                    self.disk.delay > 0 && self.disk.retry_at > t,
                )),
                Request::ReadBack(k, expected) if k.active() => {
                    out.send(Event::SavedName(k, expected.is_some(), fresh.cloned()))
                }
                _ => {}
            }
        }
    }
    fn batch(&mut self) -> Vec<String> {
        // Keep the scope attached through timeouts and rate-limit retries.
        self.pending
            .retain(|_, scope| scope.as_ref().is_none_or(RequestKey::active));
        self.pending
            .get_key_value(&self.owner)
            .map(|(id, _)| id)
            .into_iter()
            .chain(self.pending.keys().filter(|id| **id != self.owner))
            .take(USERS_BATCH)
            .cloned()
            .collect()
    }
    fn complete(
        &mut self,
        batch: Vec<String>,
        result: Result<Vec<User>, FetchFailure>,
        t: u64,
        out: &Out,
        session: &Session,
    ) {
        match result {
            Ok(mut users) => {
                self.disk.delay = 0;
                self.disk.retry_at = 0;
                users.retain(|u| batch.contains(&u.uid));
                for id in batch {
                    self.pending.remove(&id);
                    if !users.iter().any(|u| u.uid == id) {
                        // A deleted or unavailable profile must not trigger a tight retry loop.
                        self.missing.insert(id, t + 300);
                    }
                }
                for u in &users {
                    self.disk.entries.insert(u.uid.clone(), (t, u.clone()));
                }
                let fresh = users.iter().find(|u| u.uid == self.owner).cloned();
                if let Some(u) = &fresh {
                    self.disk.refresh_owner = self.waiting.iter().any(|req| {
                        matches!(req,Request::ReadBack(_,Some((first,last)))
                            if u.first_name.trim()!=first.trim() || u.last_name.trim()!=last.trim())
                    });
                }
                if !users.is_empty() {
                    out.send(Event::Users(
                        session.clone(),
                        users.into_iter().map(|u| (t, u)).collect(),
                    ));
                }
                // A confirmed edit takes precedence over a lagging server snapshot in the UI.
                self.reply(out, fresh.as_ref(), t);
            }
            Err(failure) => {
                match failure {
                    FetchFailure::Limited => {
                        self.disk.delay = self.disk.delay.saturating_mul(2).clamp(60, MAX_WAIT);
                        self.disk.retry_at = t + self.disk.delay;
                        out.send(Event::UsersLimited(session.clone(), self.disk.delay));
                    }
                    FetchFailure::Rejected => {
                        self.disk.retry_at = 0;
                        for id in batch {
                            self.pending.remove(&id);
                            self.missing.insert(id, t + 300);
                        }
                    }
                    FetchFailure::Temporary => {
                        self.disk.retry_at = t + 60;
                    }
                }
                self.reply(out, None, t);
            }
        }
    }
}

pub(super) fn start(
    dir: &Path,
    owner: String,
    session: Session,
    client: Client,
    out: Out,
) -> tmpsc::UnboundedSender<Request> {
    let mut users = Directory::load(dir, owner, now());
    let (tx, mut rx) = tmpsc::unbounded_channel();
    let cached = users.disk.entries.values().cloned().collect();
    out.send(Event::Users(session.clone(), cached));
    tokio::spawn(async move {
        // Let initial feed/chat/profile requests coalesce, then pace successive batches.
        let mut next = Instant::now() + Duration::from_millis(150);
        while session.is_active() {
            let retry = Instant::now()
                + Duration::from_secs(users.disk.retry_at.saturating_sub(now()).min(MAX_WAIT));
            tokio::select! {
                req = rx.recv() => {
                    let Some(req) = req else { break };
                    users.request(req, now(), &out);
                    continue;
                }
                _ = sleep_until(next.max(retry)), if !users.pending.is_empty() => {}
            }
            if !session.is_active() {
                break;
            }
            let batch = users.batch();
            if batch.is_empty() {
                continue;
            }
            let result =
                match tokio::time::timeout(Duration::from_secs(12), client.fetch_users(&batch))
                    .await
                {
                    Ok(reply) => reply.map_err(FetchFailure::from),
                    Err(_) => Err(FetchFailure::Temporary),
                };
            if !session.is_active() {
                break;
            }
            users.complete(batch, result, now(), &out, &session);
            if users.save().is_err() {
                log::line("user cache write failed");
            }
            next = Instant::now() + Duration::from_secs(1);
        }
    });
    tx
}
