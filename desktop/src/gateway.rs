//! The Gateway connection as an iced subscription.
//!
//! One task owns the socket. Requests come in on a channel and replies are decoded (JSON, rows,
//! Markdown) on that task, so the UI thread only swaps finished pages in. Nothing wakes while idle
//! but a 25 s ping.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use iced::Subscription;
use iced::futures::channel::mpsc;
use serde_json::{Value, json};
use tokio::sync::mpsc as cmd;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::net::{self, Auth, Endpoint};
use crate::transcript::{self, Page, SessionRow};

/// What drives the subscription. A new generation opens a new connection.
#[derive(Clone)]
pub struct Connection {
    pub generation: u64,
    pub endpoint: Endpoint,
    /// Taken (and so forgotten) by the connection that uses it.
    pub auth: Arc<Mutex<Option<Auth>>>,
}

impl Hash for Connection {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.generation.hash(state);
        self.endpoint.hash(state);
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Decode {
    Sessions,
    Transcript,
}

#[derive(Debug)]
pub struct Command {
    id: u64,
    method: &'static str,
    params: Value,
    decode: Decode,
}

#[derive(Debug, Clone)]
pub struct Handle {
    tx: cmd::UnboundedSender<Command>,
    next: Arc<AtomicU64>,
}

impl Handle {
    pub fn call(&self, method: &'static str, params: Value, decode: Decode) -> Option<u64> {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.tx.send(Command { id, method, params, decode }).ok().map(|_| id)
    }
}

#[derive(Debug, Clone)]
pub enum Reply {
    Sessions(Vec<SessionRow>),
    Transcript(Box<Page>),
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum Event {
    Connected(Handle),
    Reply { id: u64, reply: Reply, received: Instant, decoded: Instant },
    Disconnected(String),
}

pub fn subscription(connection: Connection) -> Subscription<Event> {
    Subscription::run_with(connection, run)
}

fn run(connection: &Connection) -> impl iced::futures::Stream<Item = Event> + use<> {
    let connection = connection.clone();
    iced::stream::channel(32, async move |mut out: mpsc::Sender<Event>| {
        let auth = connection.auth.lock().ok().and_then(|mut slot| slot.take());
        let Some(auth) = auth else {
            let _ = out.send(Event::Disconnected("サインインが必要です".into())).await;
            return;
        };
        let socket = match net::open(&connection.endpoint, auth).await {
            Ok(socket) => socket,
            Err(reason) => {
                let _ = out.send(Event::Disconnected(reason)).await;
                return;
            }
        };
        let (tx, mut rx) = cmd::unbounded_channel();
        if out.send(Event::Connected(Handle { tx, next: Arc::new(AtomicU64::new(0)) })).await.is_err() {
            return;
        }
        let (mut sink, mut stream) = socket.split();
        let mut pending: HashMap<u64, Decode> = HashMap::new();
        let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_secs(25), Duration::from_secs(25));
        let reason = loop {
            tokio::select! {
                command = rx.recv() => {
                    let Some(Command { id, method, params, decode }) = command else { return };
                    pending.insert(id, decode);
                    let packet = json!({"jsonrpc": "2.0", "id": id.to_string(), "method": method, "params": params});
                    if sink.send(Ws::text(packet.to_string())).await.is_err() {
                        break "Gateway に送信できませんでした";
                    }
                }
                frame = stream.next() => match frame {
                    Some(Ok(Ws::Text(text))) => {
                        let received = Instant::now();
                        if let Some((id, reply)) = decode(text.as_str(), &mut pending) {
                            let decoded = Instant::now();
                            if out.send(Event::Reply { id, reply, received, decoded }).await.is_err() {
                                return;
                            }
                        }
                    }
                    Some(Ok(Ws::Close(_))) | None => break "Gateway が接続を閉じました",
                    Some(Err(_)) => break "Gateway との接続が切れました",
                    Some(Ok(_)) => {}
                },
                _ = ping.tick() => {
                    if sink.send(Ws::Ping(Default::default())).await.is_err() {
                        break "Gateway との接続が切れました";
                    }
                }
            }
        };
        let _ = out.send(Event::Disconnected(reason.into())).await;
    })
}

/// A reply to one of our calls, decoded. Gateway events are not used by this read-only client.
fn decode(text: &str, pending: &mut HashMap<u64, Decode>) -> Option<(u64, Reply)> {
    let packet: Value = serde_json::from_str(text).ok()?;
    if packet.get("method").is_some() {
        return None;
    }
    let id = match packet.get("id")? {
        Value::String(s) => s.parse().ok()?,
        Value::Number(n) => n.as_u64()?,
        _ => return None,
    };
    let kind = pending.remove(&id)?;
    if let Some(error) = packet.get("error") {
        let message = error.get("message").and_then(Value::as_str).unwrap_or("Gateway がエラーを返しました");
        return Some((id, Reply::Failed(message.to_string())));
    }
    let Some(result) = packet.get("result") else {
        return Some((id, Reply::Failed("Gateway の応答に結果がありません".into())));
    };
    let reply = match kind {
        Decode::Sessions => Reply::Sessions(transcript::sessions(result)),
        Decode::Transcript => match transcript::page(result, text.len()) {
            Some(page) => Reply::Transcript(Box::new(page)),
            None => Reply::Failed("履歴の形式を読み取れませんでした".into()),
        },
    };
    Some((id, reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_matched_to_calls_and_events_are_ignored() {
        let mut pending = HashMap::from([(1, Decode::Sessions), (2, Decode::Transcript)]);
        assert!(decode(r#"{"method":"event","params":{}}"#, &mut pending).is_none());
        let (id, reply) = decode(r#"{"id":"1","result":{"sessions":[{"id":"a"}]}}"#, &mut pending).unwrap();
        assert_eq!(id, 1);
        assert!(matches!(reply, Reply::Sessions(rows) if rows.len() == 1));
        let (_, reply) = decode(r#"{"id":"2","error":{"message":"not_found"}}"#, &mut pending).unwrap();
        assert!(matches!(reply, Reply::Failed(m) if m == "not_found"));
        assert!(decode(r#"{"id":"2","result":{}}"#, &mut pending).is_none(), "already answered");
    }
}
