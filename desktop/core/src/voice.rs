//! Speech through the Gateway's own providers: a recording to text, and a reply to sound. Both are
//! HTTP calls beside the socket, as the Webapp makes them.

use std::time::Duration;

use serde_json::{Value, json};

use crate::images::base64_encode;
use crate::net::{self, Auth, Endpoint};
use crate::transcript::truncate;

/// A provider may take a while over a long recording or a long reply.
const TIMEOUT: Duration = Duration::from_secs(150);
/// Of a reply: a long one read aloud is several MB, a third more as base64.
const SPEECH_LIMIT: u64 = 48 << 20;
/// The most the Gateway takes of a recording.
pub const MAX_RECORDING: usize = 25_000_000;

/// The words of a recording. Empty where nothing was said.
pub async fn transcribe(ep: &Endpoint, auth: &Auth, profile: Option<&str>, mime: &str, sound: &[u8]) -> Result<String, String> {
    if sound.is_empty() {
        return Err("録音が空です".into());
    }
    if sound.len() > MAX_RECORDING {
        return Err("録音が長すぎます".into());
    }
    let body = json!({"data_url": format!("data:{mime};base64,{}", base64_encode(sound)), "mime_type": mime});
    let said = post(ep, auth, "/api/audio/transcribe", profile, &body).await?;
    let words = said.get("transcript").and_then(Value::as_str).ok_or("文字起こしの結果を読み取れませんでした")?;
    Ok(words.trim().to_string())
}

/// `text` as sound: its kind (`audio/mpeg`, …) and its bytes.
pub async fn speak(ep: &Endpoint, auth: &Auth, profile: Option<&str>, text: &str) -> Result<(String, Vec<u8>), String> {
    let said = post(ep, auth, "/api/audio/speak", profile, &json!({"text": text})).await?;
    let sound = said.get("data_url").and_then(Value::as_str).and_then(|url| url.strip_prefix("data:")?.split_once(";base64,"));
    let sound = sound.filter(|(kind, _)| kind.starts_with("audio/")).and_then(|(kind, data)| Some((kind.to_string(), net::base64(data)?)));
    sound.filter(|(_, bytes)| !bytes.is_empty()).ok_or_else(|| "音声を読み取れませんでした".to_string())
}

async fn post(ep: &Endpoint, auth: &Auth, path: &str, profile: Option<&str>, body: &Value) -> Result<Value, String> {
    let (name, value) = net::auth_header(ep, auth)?;
    let target = match profile {
        Some(profile) => format!("{path}?profile={}", net::encode_query(profile)),
        None => path.to_string(),
    };
    let headers = [(name, value.as_str()), ("Content-Type", "application/json")];
    let body = body.to_string();
    let reply = net::exchange_within(TIMEOUT, ep, "POST", &target, &headers, body.as_bytes(), SPEECH_LIMIT).await.map_err(net::io_reason)?;
    let said: Option<Value> = serde_json::from_slice(&reply.body).ok();
    match reply.status {
        200 => said.ok_or_else(|| "サーバーの応答を読み取れませんでした".into()),
        401 => Err("サインインの有効期限が切れました。もう一度サインインしてください".into()),
        404 | 405 => Err("このサーバーは音声に対応していません".into()),
        413 => Err("音声が大きすぎます".into()),
        status => {
            // Such as a provider that is not set up: the server says which.
            let why = said.as_ref().and_then(|v| v.get("detail")).and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty());
            Err(why.map_or_else(|| format!("サーバーでエラーが起きました（HTTP {status}）"), |why| truncate(why, 300).to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Answers one request with `status` and `body`, and gives what was asked.
    async fn server(status: &'static str, body: &'static str) -> (Endpoint, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ep = Endpoint::parse(&format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port())).unwrap();
        let seen = tokio::spawn(async move {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut asked = Vec::new();
            loop {
                let mut chunk = [0; 1024];
                let n = conn.read(&mut chunk).await.unwrap();
                asked.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&asked).into_owned();
                let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|l| l.parse().ok());
                    length.is_some_and(|length: usize| body.len() >= length)
                });
                if whole || n == 0 {
                    break;
                }
            }
            let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            conn.write_all(reply.as_bytes()).await.unwrap();
            conn.shutdown().await.unwrap();
            String::from_utf8_lossy(&asked).into_owned()
        });
        (ep, seen)
    }

    fn token() -> Auth {
        Auth::Token("t".into())
    }

    #[tokio::test]
    async fn a_recording_goes_as_a_data_url_to_the_profile_shown() {
        let (ep, seen) = server("200 OK", r#"{"ok":true,"transcript":" こんにちは ","provider":"x"}"#).await;
        assert_eq!(transcribe(&ep, &token(), Some("仕事"), "audio/wav", b"abc").await.unwrap(), "こんにちは");
        let asked = seen.await.unwrap();
        assert!(asked.starts_with("POST /api/audio/transcribe?profile=%E4%BB%95%E4%BA%8B HTTP/1.1"), "{asked}");
        let body: Value = serde_json::from_str(asked.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body, json!({"data_url": "data:audio/wav;base64,YWJj", "mime_type": "audio/wav"}));
    }

    #[tokio::test]
    async fn a_reply_comes_back_as_sound() {
        let (ep, seen) = server("200 OK", r#"{"ok":true,"data_url":"data:audio/mpeg;base64,YWJj","mime_type":"audio/mpeg"}"#).await;
        assert_eq!(speak(&ep, &token(), None, "読む").await.unwrap(), ("audio/mpeg".to_string(), b"abc".to_vec()));
        assert!(seen.await.unwrap().starts_with("POST /api/audio/speak HTTP/1.1"));
        let (ep, _) = server("200 OK", r#"{"ok":true,"data_url":"data:text/html;base64,YWJj"}"#).await;
        assert!(speak(&ep, &token(), None, "読む").await.is_err(), "not sound");
    }

    #[tokio::test]
    async fn what_the_server_refuses_with_is_said() {
        let (ep, _) = server("400 Bad Request", r#"{"detail":"No STT provider configured"}"#).await;
        assert_eq!(transcribe(&ep, &token(), None, "audio/wav", b"a").await.unwrap_err(), "No STT provider configured");
        let (ep, _) = server("404 Not Found", "").await;
        assert_eq!(speak(&ep, &token(), None, "a").await.unwrap_err(), "このサーバーは音声に対応していません");
        assert!(transcribe(&ep, &token(), None, "audio/wav", b"").await.is_err(), "nothing recorded");
    }
}
