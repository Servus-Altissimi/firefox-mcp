use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::oneshot,
    time::Instant,
};

use crate::{Error, launch::Config};

const EVENT_RING: usize = 1000;
// The broker may have to launch Firefox before it greets.
const GREETING_TIMEOUT: Duration = Duration::from_secs(45);
const SPAWN_TIMEOUT: Duration = Duration::from_secs(10);

/// The calls the server makes to Firefox. Tests swap in a scripted fake.
pub trait Bidi: Send + Sync + 'static {
    /// Sends one WebDriver BiDi command and returns its `result`.
    fn send(&self, method: &str, params: Value, timeout: Duration)
    -> impl Future<Output = Result<Value, Error>> + Send;
    /// Connects if needed and describes the browser.
    fn info(&self) -> impl Future<Output = Result<Info, Error>> + Send;
    /// Events received after sequence number `since`, oldest first.
    fn events(&self, since: u64) -> Vec<Event>;
}

/// The browser this server drives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Info {
    /// "attached" to a Firefox someone started, or "launched" by this server with its own profile.
    pub mode: String,
    /// The WebDriver BiDi endpoint.
    pub endpoint: String,
    /// Firefox version.
    pub browser: String,
    pub headless: bool,
    /// Profile directory of a launched Firefox.
    pub profile: Option<String>,
    /// This profile's name in Firefox's own `profiles.ini`, if it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub seq: u64,
    pub method: String,
    pub params: Value,
}

#[derive(Default)]
struct Events {
    last: u64,
    ring: VecDeque<Event>,
}

impl Events {
    fn push(&mut self, method: String, params: Value) {
        self.last += 1;
        if self.ring.len() == EVENT_RING {
            self.ring.pop_front();
        }
        self.ring.push_back(Event { seq: self.last, method, params });
    }
}

type Reply = Result<Value, Error>;

struct Link {
    write: tokio::sync::Mutex<OwnedWriteHalf>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>,
    alive: Arc<AtomicBool>,
    next: AtomicU64,
    info: Info,
}

/// Talks to Firefox through the broker process, starting the broker when none is running.
pub struct Broker {
    config: Config,
    exe: PathBuf,
    link: tokio::sync::Mutex<Option<Arc<Link>>>,
    events: Arc<Mutex<Events>>,
}

impl Broker {
    /// `exe` is the firefox-mcp binary, started as `exe broker` when no broker is running.
    pub fn new(config: Config, exe: PathBuf) -> Self {
        Self { config, exe, link: tokio::sync::Mutex::default(), events: Arc::default() }
    }

    async fn link(&self) -> Result<Arc<Link>, Error> {
        let mut slot = self.link.lock().await;
        if let Some(link) = slot.as_ref()
            && link.alive.load(Ordering::Acquire)
        {
            return Ok(Arc::clone(link));
        }
        let link = Arc::new(self.open().await?);
        *slot = Some(Arc::clone(&link));
        Ok(link)
    }

    async fn open(&self) -> Result<Link, Error> {
        let path = self.config.socket();
        let log = path.with_extension("log");
        let stream = match UnixStream::connect(&path).await {
            Ok(stream) => stream,
            Err(_) => spawn(&self.exe, &self.config, &path, &log).await?,
        };
        let (read, write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let greeting = tokio::time::timeout(GREETING_TIMEOUT, lines.next_line()).await;
        let info = match greeting {
            Ok(Ok(Some(line))) => serde_json::from_str::<Info>(&line)
                .map_err(|e| Error::Connect(format!("unexpected broker greeting: {e}")))?,
            Ok(_) => return Err(Error::Connect(broker_failure(&log))),
            Err(_) => return Err(Error::Connect("the broker did not connect to Firefox within 45 s".into())),
        };
        // Only needed to explain a failed start.
        let _ = std::fs::remove_file(&log);
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>> = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        tokio::spawn(read_replies(lines, Arc::clone(&pending), Arc::clone(&alive), Arc::clone(&self.events)));
        Ok(Link { write: tokio::sync::Mutex::new(write), pending, alive, next: AtomicU64::new(1), info })
    }
}

/// Starts `firefox-mcp broker` detached and waits for its socket.
async fn spawn(exe: &PathBuf, config: &Config, path: &PathBuf, log: &PathBuf) -> Result<UnixStream, Error> {
    let stderr = std::fs::File::create(log).map_err(|e| Error::Connect(format!("create {}: {e}", log.display())))?;
    let mut command = std::process::Command::new(exe);
    command.arg("broker").stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
    config.export(&mut command);
    // Its own process group, so closing this server does not take the shared session down.
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().map_err(|e| Error::Connect(format!("start broker: {e}")))?;
    let deadline = Instant::now() + SPAWN_TIMEOUT;
    while Instant::now() < deadline {
        if let Ok(stream) = UnixStream::connect(path).await {
            return Ok(stream);
        }
        if let Ok(Some(_)) = child.try_wait() {
            // It may have lost a bind race to another server's broker, which is fine.
            return UnixStream::connect(path).await.map_err(|_| Error::Connect(broker_failure(log)));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(Error::Connect(format!("the broker did not open {} in time", path.display())))
}

fn broker_failure(log: &PathBuf) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    match text.lines().rev().find(|l| !l.trim().is_empty()) {
        Some(line) => line.trim().to_string(),
        None => format!("the broker exited without a reason; see {}", log.display()),
    }
}

async fn read_replies(
    mut lines: Lines<BufReader<OwnedReadHalf>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>,
    alive: Arc<AtomicBool>,
    events: Arc<Mutex<Events>>,
) {
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(mut message) = serde_json::from_str::<Value>(&line) else { continue };
        if message["type"] == "event" {
            let method = message["method"].as_str().unwrap_or_default().to_string();
            events.lock().unwrap().push(method, message["params"].take());
            continue;
        }
        let Some(id) = message["id"].as_u64() else { continue };
        let Some(waiter) = pending.lock().unwrap().remove(&id) else { continue };
        let reply = match message["type"].as_str() {
            Some("success") => Ok(message["result"].take()),
            _ => Err(Error::remote(
                message["error"].as_str().unwrap_or("unknown error"),
                message["message"].as_str().unwrap_or_default(),
            )),
        };
        // The caller may have timed out and stopped waiting.
        let _ = waiter.send(reply);
    }
    alive.store(false, Ordering::Release);
    // Dropping the senders wakes every waiter with Closed.
    pending.lock().unwrap().clear();
}

impl Bidi for Broker {
    async fn send(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, Error> {
        let link = self.link().await?;
        let id = link.next.fetch_add(1, Ordering::Relaxed);
        let (waiter, reply) = oneshot::channel();
        link.pending.lock().unwrap().insert(id, waiter);
        let line = format!("{}\n", json!({ "id": id, "method": method, "params": params }));
        if link.write.lock().await.write_all(line.as_bytes()).await.is_err() {
            link.pending.lock().unwrap().remove(&id);
            link.alive.store(false, Ordering::Release);
            return Err(Error::Closed);
        }
        match tokio::time::timeout(timeout, reply).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(Error::Closed),
            Err(_) => {
                link.pending.lock().unwrap().remove(&id);
                Err(Error::Timeout { method: method.into(), ms: timeout.as_millis() as u64 })
            }
        }
    }

    async fn info(&self) -> Result<Info, Error> {
        Ok(self.link().await?.info.clone())
    }

    fn events(&self, since: u64) -> Vec<Event> {
        self.events.lock().unwrap().ring.iter().filter(|e| e.seq > since).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_drops_oldest() {
        let mut events = Events::default();
        for n in 0..EVENT_RING + 5 {
            events.push("log.entryAdded".into(), json!(n));
        }
        assert_eq!(events.ring.len(), EVENT_RING);
        assert_eq!(events.ring.front().unwrap().seq, 6);
        assert_eq!(events.last, EVENT_RING as u64 + 5);
    }
}
