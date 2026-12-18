//! The Gateway connection, independent of any UI.
//!
//! One task owns the socket ([`serve`]). Requests come in on a channel and replies are decoded
//! (JSON, rows, and Markdown with the front end's parser) on that task, so a UI thread only swaps
//! finished pages in. Nothing wakes while idle but a 25 s ping, and a call's deadline while it is
//! unanswered.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures_util::{Sink, SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc as cmd;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::live::GatewayEvent;
use crate::net::{self, Auth, Cookies, Endpoint, Refusal};
use crate::transcript::{self, Page, SessionRow};

/// Why a call failed that was given no answer: it may still have been carried out.
pub const UNANSWERED: &str = "Gateway が時間内に応答しませんでした";

/// A call the Gateway has not answered by then fails, though the socket stays open.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
/// How often the socket is pinged. Two pings in a row unanswered, and it is given up.
const PING: Duration = Duration::from_secs(25);

#[derive(Debug, Clone, Copy)]
pub enum Decode {
    Sessions,
    Transcript,
    /// The result as it came (a snapshot, a receipt, a status).
    Value,
    /// As [`Decode::Value`], for a change fenced on a revision: a refusal that names the current
    /// one is [`Reply::Stale`], to send again with it.
    Mutation,
}

#[derive(Debug)]
pub struct Command {
    id: u64,
    method: &'static str,
    params: Value,
    decode: Decode,
}

impl Command {
    /// What was asked. For tests of a front end (see [`Handle::detached`]).
    #[doc(hidden)]
    pub fn call(&self) -> (u64, &'static str, &Value) {
        (self.id, self.method, &self.params)
    }
}

/// A call sent and not yet answered.
#[derive(Debug)]
struct Pending {
    decode: Decode,
    deadline: tokio::time::Instant,
}

/// Takes the calls whose deadline has passed out of `pending`.
fn expire(pending: &mut HashMap<u64, Pending>, now: tokio::time::Instant) -> Vec<u64> {
    let mut gone: Vec<u64> = pending
        .iter()
        .filter(|(_, p)| p.deadline <= now)
        .map(|(id, _)| *id)
        .collect();
    gone.sort_unstable();
    for id in &gone {
        pending.remove(id);
    }
    gone
}

#[derive(Debug, Clone)]
pub struct Handle {
    tx: cmd::UnboundedSender<Command>,
    next: Arc<AtomicU64>,
}

impl Handle {
    pub fn call(&self, method: &'static str, params: Value, decode: Decode) -> Option<u64> {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.tx
            .send(Command {
                id,
                method,
                params,
                decode,
            })
            .ok()
            .map(|_| id)
    }

    /// A handle with no socket behind it, and the calls sent through it. For tests of a front end.
    #[doc(hidden)]
    pub fn detached() -> (Self, cmd::UnboundedReceiver<Command>) {
        let (tx, rx) = cmd::unbounded_channel();
        (
            Self {
                tx,
                next: Arc::new(AtomicU64::new(0)),
            },
            rx,
        )
    }
}

/// `M` is a reply body parsed by the front end's Markdown parser (see [`serve`]).
#[derive(Debug, Clone)]
pub enum Reply<M = ()> {
    Sessions(Vec<SessionRow>),
    Transcript(Box<Page<M>>),
    Value(Value),
    /// The change was asked for against an older state than the Gateway's.
    Stale {
        revision: u64,
        generation: u64,
    },
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum Event<M = ()> {
    /// With the session cookies to connect with next time (none for a token).
    Connected {
        handle: Handle,
        cookies: Option<Cookies>,
    },
    Reply {
        id: u64,
        reply: Reply<M>,
        received: Instant,
        decoded: Instant,
    },
    /// Something that happened on the Gateway: the turn of an attached conversation, or the list.
    Notify(Box<GatewayEvent>),
    /// `sign_in`: the server wants a password again, so the saved session is of no more use.
    Disconnected { reason: String, sign_in: bool },
}

impl<M> Event<M> {
    fn disconnected(reason: impl Into<String>) -> Self {
        Self::Disconnected {
            reason: reason.into(),
            sign_in: false,
        }
    }
}

/// Opens the socket with `auth` and serves calls made through the [`Handle`] sent first, until the
/// connection ends or `out` is closed. Every event goes to `out`; reply bodies are parsed with
/// `parse` here, on the connection's task.
pub async fn serve<M, S>(endpoint: &Endpoint, auth: Option<Auth>, out: &mut S, parse: fn(&str) -> M)
where
    S: Sink<Event<M>> + Unpin,
{
    serve_pinging(endpoint, auth, out, parse, PING).await;
}

async fn serve_pinging<M, S>(
    endpoint: &Endpoint,
    auth: Option<Auth>,
    out: &mut S,
    parse: fn(&str) -> M,
    every: Duration,
) where
    S: Sink<Event<M>> + Unpin,
{
    let Some(auth) = auth else {
        let _ = out
            .send(Event::Disconnected {
                reason: "サインインが必要です".into(),
                sign_in: true,
            })
            .await;
        return;
    };
    let opened = match net::open(endpoint, auth).await {
        Ok(opened) => opened,
        Err(refusal) => {
            let event = match refusal {
                Refusal::SignIn(reason) => Event::Disconnected {
                    reason,
                    sign_in: true,
                },
                Refusal::Failed(reason) => Event::disconnected(reason),
            };
            let _ = out.send(event).await;
            return;
        }
    };
    let net::Opened { socket, cookies } = opened;
    let (tx, mut rx) = cmd::unbounded_channel();
    let handle = Handle {
        tx,
        next: Arc::new(AtomicU64::new(0)),
    };
    if out
        .send(Event::Connected { handle, cookies })
        .await
        .is_err()
    {
        return;
    }
    let (mut sink, mut stream) = socket.split();
    let mut pending: HashMap<u64, Pending> = HashMap::new();
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    // A process that was frozen does not owe the pings it missed.
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Pings with nothing heard since: a socket can look open long after the other end is gone.
    let mut unanswered = 0;
    let reason = loop {
        let next_deadline = pending.values().map(|p| p.deadline).min();
        tokio::select! {
            command = rx.recv() => {
                let Some(Command { id, method, params, decode }) = command else { return };
                pending.insert(id, Pending { decode, deadline: tokio::time::Instant::now() + CALL_TIMEOUT });
                let packet = json!({"jsonrpc": "2.0", "id": id.to_string(), "method": method, "params": params});
                if sink.send(Ws::text(packet.to_string())).await.is_err() {
                    break "Gateway に送信できませんでした";
                }
            }
            frame = stream.next() => match frame {
                Some(Ok(Ws::Text(text))) => {
                    unanswered = 0;
                    let received = Instant::now();
                    let event = match decode(text.as_str(), &mut pending, parse) {
                        Some(Decoded::Reply(id, reply)) => Event::Reply { id, reply, received, decoded: Instant::now() },
                        Some(Decoded::Notify(event)) => Event::Notify(event),
                        None => continue,
                    };
                    if out.send(event).await.is_err() {
                        return;
                    }
                }
                Some(Ok(Ws::Close(_))) | None => break "Gateway が接続を閉じました",
                Some(Err(_)) => break "Gateway との接続が切れました",
                // A pong, or a ping of the server's own.
                Some(Ok(_)) => unanswered = 0,
            },
            _ = ping.tick() => {
                if unanswered >= 2 {
                    break "Gateway が応答しなくなりました";
                }
                unanswered += 1;
                if sink.send(Ws::Ping(Default::default())).await.is_err() {
                    break "Gateway との接続が切れました";
                }
            }
            _ = tokio::time::sleep_until(next_deadline.unwrap_or_else(tokio::time::Instant::now)), if next_deadline.is_some() => {
                // Its reply, if it comes later, no longer matches a pending call and is dropped.
                for id in expire(&mut pending, tokio::time::Instant::now()) {
                    let at = Instant::now();
                    let reply = Reply::Failed(UNANSWERED.into());
                    if out.send(Event::Reply { id, reply, received: at, decoded: at }).await.is_err() {
                        return;
                    }
                }
            }
        }
    };
    let _ = out.send(Event::disconnected(reason)).await;
}

enum Decoded<M> {
    Reply(u64, Reply<M>),
    Notify(Box<GatewayEvent>),
}

/// A reply to one of our calls, or an event, decoded.
fn decode<M>(
    text: &str,
    pending: &mut HashMap<u64, Pending>,
    parse: fn(&str) -> M,
) -> Option<Decoded<M>> {
    let packet: Value = serde_json::from_str(text).ok()?;
    if let Some(method) = packet.get("method") {
        if method != "event" {
            return None;
        }
        return GatewayEvent::from_params(packet.get("params")?)
            .map(|e| Decoded::Notify(Box::new(e)));
    }
    let id = match packet.get("id")? {
        Value::String(s) => s.parse().ok()?,
        Value::Number(n) => n.as_u64()?,
        _ => return None,
    };
    let kind = pending.remove(&id)?.decode;
    if let Some(error) = packet.get("error") {
        let fence = |key: &str| {
            error
                .get("data")
                .and_then(|d| d.get(key))
                .and_then(Value::as_u64)
        };
        if let (Decode::Mutation, Some(revision)) = (kind, fence("revision")) {
            let generation = fence("execution_generation").unwrap_or(0);
            return Some(Decoded::Reply(
                id,
                Reply::Stale {
                    revision,
                    generation,
                },
            ));
        }
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Gateway がエラーを返しました");
        return Some(Decoded::Reply(id, Reply::Failed(message.to_string())));
    }
    let Some(result) = packet.get("result") else {
        return Some(Decoded::Reply(
            id,
            Reply::Failed("Gateway の応答に結果がありません".into()),
        ));
    };
    let reply = match kind {
        Decode::Value | Decode::Mutation => Reply::Value(result.clone()),
        Decode::Sessions => match transcript::sessions(result) {
            Some(rows) => Reply::Sessions(rows),
            None => Reply::Failed("会話一覧の形式を読み取れませんでした".into()),
        },
        Decode::Transcript => match transcript::page(result, text.len(), parse) {
            Some(page) => Reply::Transcript(Box::new(page)),
            None => Reply::Failed("履歴の形式を読み取れませんでした".into()),
        },
    };
    Some(Decoded::Reply(id, reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_markdown(_: &str) {}

    fn reply_of(decoded: Option<Decoded<()>>) -> Option<(u64, Reply<()>)> {
        match decoded {
            Some(Decoded::Reply(id, reply)) => Some((id, reply)),
            _ => None,
        }
    }

    fn pending(calls: &[(u64, Decode, u64)]) -> (HashMap<u64, Pending>, tokio::time::Instant) {
        let start = tokio::time::Instant::now();
        let map = calls
            .iter()
            .map(|&(id, decode, secs)| {
                (
                    id,
                    Pending {
                        decode,
                        deadline: start + Duration::from_secs(secs),
                    },
                )
            })
            .collect();
        (map, start)
    }

    #[test]
    fn replies_are_matched_to_calls_and_events_are_passed_on() {
        let (mut pending, _) = pending(&[
            (1, Decode::Sessions, 20),
            (2, Decode::Transcript, 20),
            (3, Decode::Sessions, 20),
            (4, Decode::Value, 20),
        ]);
        assert!(
            decode(
                r#"{"method":"event","params":{}}"#,
                &mut pending,
                no_markdown
            )
            .is_none()
        );
        let event = decode(
            r#"{"method":"event","params":{"type":"message.delta","session_id":"s","seq":3,"payload":{"text":"a"}}}"#,
            &mut pending,
            no_markdown,
        );
        assert!(
            matches!(event, Some(Decoded::Notify(e)) if e.kind == "message.delta" && e.seq == Some(3))
        );
        assert!(
            decode(
                r#"{"method":"approval","id":"x","params":{}}"#,
                &mut pending,
                no_markdown
            )
            .is_none()
        );
        let (id, reply) = reply_of(decode(
            r#"{"id":"1","result":{"sessions":[{"id":"a"}]}}"#,
            &mut pending,
            no_markdown,
        ))
        .unwrap();
        assert_eq!(id, 1);
        assert!(matches!(reply, Reply::Sessions(rows) if rows.len() == 1));
        let (_, reply) = reply_of(decode(
            r#"{"id":"2","error":{"message":"not_found"}}"#,
            &mut pending,
            no_markdown,
        ))
        .unwrap();
        assert!(matches!(reply, Reply::Failed(m) if m == "not_found"));
        assert!(
            decode(r#"{"id":"2","result":{}}"#, &mut pending, no_markdown).is_none(),
            "already answered"
        );
        let (_, reply) = reply_of(decode(
            r#"{"id":"3","result":null}"#,
            &mut pending,
            no_markdown,
        ))
        .unwrap();
        assert!(
            matches!(reply, Reply::Failed(_)),
            "a null list is not an empty one"
        );
        let (_, reply) = reply_of(decode(
            r#"{"id":"4","result":{"status":"queued"}}"#,
            &mut pending,
            no_markdown,
        ))
        .unwrap();
        assert!(matches!(reply, Reply::Value(v) if v["status"] == "queued"));
    }

    #[test]
    fn a_change_refused_as_stale_carries_the_current_fences() {
        let refusal = r#"{"id":"1","error":{"message":"revision_conflict","data":{"revision":4,"execution_generation":2}}}"#;
        let (mut waiting, _) = pending(&[(1, Decode::Mutation, 20)]);
        let (_, reply) = reply_of(decode(refusal, &mut waiting, no_markdown)).unwrap();
        assert!(matches!(
            reply,
            Reply::Stale {
                revision: 4,
                generation: 2
            }
        ));
        // Refused for another reason, or asked by another kind of call, it is a failure.
        let (mut waiting, _) = pending(&[(1, Decode::Mutation, 20)]);
        let busy =
            r#"{"id":"1","error":{"message":"session_busy","data":{"reason":"session_busy"}}}"#;
        let (_, reply) = reply_of(decode(busy, &mut waiting, no_markdown)).unwrap();
        assert!(matches!(reply, Reply::Failed(m) if m == "session_busy"));
        let (mut waiting, _) = pending(&[(1, Decode::Value, 20)]);
        let (_, reply) = reply_of(decode(refusal, &mut waiting, no_markdown)).unwrap();
        assert!(matches!(reply, Reply::Failed(_)));
    }

    #[tokio::test]
    async fn a_socket_that_stops_answering_is_given_up() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = Endpoint::parse(&format!(
            "http://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let server = tokio::spawn(async move {
            let (conn, _) = listener.accept().await.unwrap();
            let _socket = tokio_tungstenite::accept_async(conn).await.unwrap();
            // Open, and never read again: no ping is answered.
            std::future::pending::<()>().await;
        });
        let (events, mut heard) = cmd::unbounded_channel::<Event<()>>();
        let out = futures_util::sink::unfold(events, |events, event| async move {
            events.send(event).map_err(drop)?;
            Ok::<_, ()>(events)
        });
        let mut out = std::pin::pin!(out);
        let auth = Some(Auth::Token("t".into()));
        let served = serve_pinging(
            &endpoint,
            auth,
            &mut out,
            no_markdown,
            Duration::from_millis(20),
        );
        tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .expect("given up");
        assert!(matches!(heard.recv().await, Some(Event::Connected { .. })));
        assert!(
            matches!(heard.recv().await, Some(Event::Disconnected { sign_in: false, reason }) if reason.contains("応答"))
        );
        server.abort();
    }

    #[test]
    fn unanswered_calls_expire_and_their_late_replies_are_dropped() {
        let (mut pending, start) = pending(&[
            (1, Decode::Transcript, 5),
            (2, Decode::Transcript, 20),
            (3, Decode::Sessions, 5),
        ]);
        assert!(expire(&mut pending, start + Duration::from_secs(4)).is_empty());
        assert_eq!(
            expire(&mut pending, start + Duration::from_secs(5)),
            vec![1, 3]
        );
        assert_eq!(pending.len(), 1);
        assert!(
            decode(
                r#"{"id":"1","result":{"session_id":"s","rows":[]}}"#,
                &mut pending,
                no_markdown
            )
            .is_none()
        );
    }
}
