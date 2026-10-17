//! Holds the one BiDi session a Firefox allows, for as long as that Firefox runs.
//!
//! Firefox 157 never ends a session whose socket closed without `session.end`, and refuses every
//! later `session.new`. A server killed mid-session would lock the browser until it restarts, so
//! the session lives here instead, shared by every server over a unix socket.

use std::{collections::HashMap, io::ErrorKind, path::Path};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    signal::unix::{SignalKind, signal},
    sync::mpsc,
};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    Error,
    launch::{self, Config, Socket},
};

const EVENTS: [&str; 6] = [
    "log.entryAdded",
    "network.responseCompleted",
    "network.fetchError",
    "browsingContext.userPromptOpened",
    "browsingContext.userPromptClosed",
    "browsingContext.contextDestroyed",
];

/// Methods a client may not send: they would end or reshape the session every client shares.
const RESERVED: [&str; 2] = ["session.", "browser.close"];

/// Masks the `navigator.webdriver` automation flag in every new realm (BiDi reports it true while a
/// session is attached, the one Firefox-specific bot tell). Best effort, on unless `FIREFOX_MCP_STEALTH=0`.
const STEALTH: &str = "() => { try { Object.defineProperty(Navigator.prototype, 'webdriver', \
    { get: () => false, configurable: true }); } catch (e) {} }";

enum Command {
    Call { client: u64, id: Value, method: String, params: Value },
    Gone(u64),
}

/// Runs the broker until Firefox closes the socket or the broker is signalled.
/// Returns at once if another broker already serves this socket.
pub async fn run(config: Config) -> Result<(), Error> {
    let path = config.socket();
    let Some(listener) = bind(&path).await? else { return Ok(()) };
    let result = serve(&config, listener).await;
    // Only this process bound the path, so removing it cannot hit another broker's socket.
    let _ = std::fs::remove_file(&path);
    result
}

async fn bind(path: &Path) -> Result<Option<UnixListener>, Error> {
    match UnixListener::bind(path) {
        Ok(listener) => return Ok(Some(listener)),
        Err(e) if e.kind() != ErrorKind::AddrInUse => {
            return Err(Error::Connect(format!("bind {}: {e}", path.display())));
        }
        Err(_) => {}
    }
    if UnixStream::connect(path).await.is_ok() {
        return Ok(None);
    }
    std::fs::remove_file(path).map_err(|e| Error::Connect(format!("remove stale {}: {e}", path.display())))?;
    UnixListener::bind(path).map(Some).map_err(|e| Error::Connect(format!("bind {}: {e}", path.display())))
}

async fn serve(config: &Config, listener: UnixListener) -> Result<(), Error> {
    let (endpoint, mut socket) = launch::open(config).await?;
    let capabilities = json!({"alwaysMatch": {"unhandledPromptBehavior": {"default": "ignore"}}});
    let session = handshake(&mut socket, 1, "session.new", json!({ "capabilities": capabilities })).await?;
    handshake(&mut socket, 2, "session.subscribe", json!({ "events": EVENTS })).await?;
    if std::env::var("FIREFOX_MCP_STEALTH").as_deref() != Ok("0") {
        let _ = handshake(&mut socket, 3, "script.addPreloadScript", json!({ "functionDeclaration": STEALTH })).await;
    }
    let info = json!({
        "type": "info",
        "mode": if endpoint.launched { "launched" } else { "attached" },
        "endpoint": endpoint.url,
        "browser": session["capabilities"]["browserVersion"],
        "headless": session["capabilities"]["moz:headless"],
        "profile": endpoint.dir.map(|p| p.display().to_string()),
        "profile_name": endpoint.name,
    })
    .to_string();

    let (mut sink, mut stream) = socket.split();
    let (commands, mut inbox) = mpsc::unbounded_channel();
    let mut clients: HashMap<u64, mpsc::UnboundedSender<String>> = HashMap::new();
    let mut pending: HashMap<u64, (u64, Value)> = HashMap::new();
    let (mut next_client, mut next_id) = (0u64, 10u64);
    let mut term = signal(SignalKind::terminate()).map_err(|e| Error::Connect(e.to_string()))?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|e| Error::Connect(e.to_string()))?;

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((connection, _)) = accepted else { continue };
                next_client += 1;
                let outbox = attach(connection, next_client, commands.clone());
                // A client that left before reading the greeting is dropped on its first send.
                let _ = outbox.send(info.clone());
                clients.insert(next_client, outbox);
            }
            Some(command) = inbox.recv() => match command {
                Command::Gone(client) => {
                    clients.remove(&client);
                }
                Command::Call { client, id, method, params } => {
                    if RESERVED.iter().any(|r| method.starts_with(r)) {
                        let refusal = json!({
                            "type": "error", "id": id, "error": "unsupported operation",
                            "message": format!("{method} is reserved for the broker that owns the session"),
                        });
                        if let Some(outbox) = clients.get(&client) {
                            let _ = outbox.send(refusal.to_string());
                        }
                        continue;
                    }
                    next_id += 1;
                    pending.insert(next_id, (client, id));
                    let line = json!({ "id": next_id, "method": method, "params": params }).to_string();
                    if sink.send(Message::text(line)).await.is_err() {
                        break;
                    }
                }
            },
            message = stream.next() => match message {
                Some(Ok(Message::Text(text))) => route(text.as_str(), &clients, &mut pending),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            _ = term.recv() => {
                end(&mut sink).await;
                break;
            }
            _ = interrupt.recv() => {
                end(&mut sink).await;
                break;
            }
        }
    }
    Ok(())
}

/// Sends one command before the broker starts routing and returns its result.
async fn handshake(socket: &mut Socket, id: u64, method: &str, params: Value) -> Result<Value, Error> {
    let line = json!({ "id": id, "method": method, "params": params }).to_string();
    socket.send(Message::text(line)).await.map_err(|e| Error::Connect(e.to_string()))?;
    while let Some(message) = socket.next().await {
        let Ok(Message::Text(text)) = message else { continue };
        let Ok(reply) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        if reply["id"] != id {
            continue;
        }
        if reply["type"] == "error" {
            let message = reply["message"].as_str().unwrap_or_default();
            if message.contains("Maximum number of active sessions") {
                return Err(Error::Connect(
                    "this Firefox already has a WebDriver session (another tool, or a client that died without \
                     ending it); restart that Firefox to free it"
                        .into(),
                ));
            }
            return Err(Error::Connect(format!("{method}: {message}")));
        }
        return Ok(reply["result"].clone());
    }
    Err(Error::Connect(format!("Firefox closed the socket during {method}")))
}

async fn end<S: SinkExt<Message> + Unpin>(sink: &mut S) {
    let line = json!({ "id": 1, "method": "session.end", "params": {} }).to_string();
    // Best effort on the way out: the browser may already be gone.
    let _ = sink.send(Message::text(line)).await;
    let _ = sink.flush().await;
}

/// Sends a reply to the client that asked, with its own id restored, or an event to every client.
fn route(text: &str, clients: &HashMap<u64, mpsc::UnboundedSender<String>>, pending: &mut HashMap<u64, (u64, Value)>) {
    let Ok(mut message) = serde_json::from_str::<Value>(text) else { return };
    if let Some(id) = message["id"].as_u64() {
        let Some((client, original)) = pending.remove(&id) else { return };
        message["id"] = original;
        if let Some(object) = message.as_object_mut() {
            object.remove("stacktrace");
        }
        if let Some(outbox) = clients.get(&client) {
            let _ = outbox.send(message.to_string());
        }
    } else if message["type"] == "event" {
        let line = message.to_string();
        for outbox in clients.values() {
            let _ = outbox.send(line.clone());
        }
    }
}

/// Starts the reader and writer tasks for one client; returns the queue that writes to it.
fn attach(
    connection: UnixStream,
    client: u64,
    commands: mpsc::UnboundedSender<Command>,
) -> mpsc::UnboundedSender<String> {
    let (read, mut write) = connection.into_split();
    let (outbox, mut queue) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = queue.recv().await {
            if write.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let replies = outbox.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(request) = serde_json::from_str::<Value>(&line) else {
                let _ = replies.send(
                    json!({"type": "error", "id": null, "error": "invalid argument", "message": "not JSON"})
                        .to_string(),
                );
                continue;
            };
            let call = Command::Call {
                client,
                id: request["id"].clone(),
                method: request["method"].as_str().unwrap_or_default().to_string(),
                params: request.get("params").cloned().unwrap_or_else(|| json!({})),
            };
            if commands.send(call).is_err() {
                break;
            }
        }
        let _ = commands.send(Command::Gone(client));
    });
    outbox
}
