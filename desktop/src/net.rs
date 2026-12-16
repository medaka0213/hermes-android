//! Reaching a Hermes Gateway: its origin, sign-in, and the `hermes-gateway-v1` socket.
//!
//! Two ways in, both from the Gateway's own contract:
//! * Webapp password sign-in (as the Android client): `/auth/password-login`, then a single-use
//!   `/api/webapp/socket-ticket`, then `/api/ws` with the ticket in `Sec-WebSocket-Protocol`.
//!   The password is sent once and never kept; a reconnect signs in again.
//! * A session token read from a file (the Desktop's "Session token" connection, or the loopback
//!   Webapp's `webapp/session-token`): `/api/ws?token=`.

use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

pub const PROTOCOL: &str = "hermes-gateway-v1";
const TICKET_PREFIX: &str = "hermes-gateway-ticket.";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_TIMEOUT: Duration = Duration::from_secs(18);
const HTTP_BODY_LIMIT: u64 = 1 << 20;
/// Transcript pages are at most 2 MiB of JSON; leave room, as the Android client does.
const FRAME_LIMIT: usize = 16 << 20;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
pub type Conn = Box<dyn Io>;
pub type Socket = WebSocketStream<Conn>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub secure: bool,
    /// Lower case; an IPv6 literal keeps its brackets.
    pub host: String,
    pub port: u16,
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

impl Endpoint {
    /// Accepts an HTTPS origin or a bare host name. Plain HTTP only reaches this computer.
    pub fn parse(input: &str) -> Result<Self, String> {
        let value = input.trim();
        if value.is_empty() {
            return Err("サーバーの URL を入力してください".into());
        }
        if value.len() > 512 {
            return Err("URL が長すぎます".into());
        }
        let full = if value.contains("://") { value.to_string() } else { format!("https://{value}") };
        let url = url::Url::parse(&full).map_err(|_| "URL を読み取れません".to_string())?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("URL にユーザー名やパスワードを含めないでください".into());
        }
        if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
            return Err("パスのないサーバーの URL（例: https://hermes.example.com）を入力してください".into());
        }
        let host = url.host_str().ok_or_else(|| "ホスト名がありません".to_string())?.to_ascii_lowercase();
        let secure = match url.scheme() {
            "https" => true,
            "http" if is_loopback(&host) => false,
            "http" => return Err("HTTP はこの PC 内（127.0.0.1）にだけ使えます。HTTPS の URL を入力してください".into()),
            _ => return Err("https:// で始まる URL を入力してください".into()),
        };
        let port = url.port_or_known_default().ok_or_else(|| "ポート番号を読み取れません".to_string())?;
        Ok(Self { secure, host, port })
    }

    fn default_port(&self) -> u16 {
        if self.secure { 443 } else { 80 }
    }

    fn authority(&self) -> String {
        if self.port == self.default_port() { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }

    pub fn origin(&self) -> String {
        format!("{}://{}", if self.secure { "https" } else { "http" }, self.authority())
    }

    fn socket_base(&self) -> String {
        format!("{}://{}", if self.secure { "wss" } else { "ws" }, self.authority())
    }

    fn dial_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }
}

pub enum Auth {
    Token(String),
    Password { user: String, password: String },
}

fn tls() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            // ring rather than aws-lc: no C toolchain (CMake/NASM) is needed to build on Windows.
            #[allow(deprecated)]
            let provider = rustls::crypto::ring::default_provider();
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .expect("ring supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

async fn connect(ep: &Endpoint) -> io::Result<Conn> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((ep.dial_host(), ep.port)))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect"))??;
    tcp.set_nodelay(true)?;
    if !ep.secure {
        return Ok(Box::new(tcp));
    }
    let name = rustls::pki_types::ServerName::try_from(ep.dial_host().to_string())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "server name"))?;
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, tokio_rustls::TlsConnector::from(tls()).connect(name, tcp))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "tls"))??;
    Ok(Box::new(stream))
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    fn header_values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn decode_chunked(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data.windows(2).position(|w| w == b"\r\n")?;
        let size_text = std::str::from_utf8(&data[..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        if data.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

pub fn parse_response(raw: &[u8]) -> Option<Response> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let rest = &raw[split + 4..];
    let chunked = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked"));
    let body = if chunked { decode_chunked(rest)? } else { rest.to_vec() };
    Some(Response { status, headers, body })
}

/// One HTTP/1.1 exchange on its own connection. Redirects are never followed.
async fn request(ep: &Endpoint, path: &str, headers: &[(&str, &str)], body: &[u8]) -> io::Result<Response> {
    let mut conn = connect(ep).await?;
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nAccept: application/json\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n",
        ep.authority(),
        ep.origin(),
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let exchange = async {
        conn.write_all(head.as_bytes()).await?;
        conn.write_all(body).await?;
        conn.flush().await?;
        let mut raw = Vec::new();
        match (&mut conn).take(HTTP_BODY_LIMIT).read_to_end(&mut raw).await {
            Ok(_) => {}
            // A server that closes without TLS close_notify still sent the whole reply.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && !raw.is_empty() => {}
            Err(e) => return Err(e),
        }
        parse_response(&raw).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "http"))
    };
    tokio::time::timeout(HTTP_TIMEOUT, exchange)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "http"))?
}

fn io_reason(e: io::Error) -> String {
    let text = e.to_string().to_ascii_lowercase();
    if e.kind() == io::ErrorKind::TimedOut {
        "サーバーが時間内に応答しませんでした".into()
    } else if text.contains("certificate") || text.contains("tls") {
        "サーバーの証明書を確認できませんでした".into()
    } else {
        "サーバーに接続できませんでした".into()
    }
}

fn refused(status: u16, signing_in: bool) -> Option<String> {
    Some(match status {
        200 => return None,
        429 => "試行が多すぎます。しばらく待ってからやり直してください".into(),
        401 | 403 if signing_in => "ユーザー名かパスワードが違います".into(),
        401 | 403 => "サインインの有効期限が切れました".into(),
        300..=399 => "サーバーが別の場所へ転送しようとしました。Webapp の URL を確かめてください".into(),
        _ => "サーバーでエラーが起きました".into(),
    })
}

fn valid_ticket(ticket: &str) -> bool {
    !ticket.is_empty() && ticket.len() <= 4096 && ticket.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.~-".contains(&b))
}

fn percent_encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Signs in if needed and opens the Gateway socket.
pub async fn open(ep: &Endpoint, auth: Auth) -> Result<Socket, String> {
    match auth {
        Auth::Token(token) => {
            // The loopback `?token=` path predates the subprotocols: it answers without choosing one.
            let url = format!("{}/api/ws?token={}", ep.socket_base(), percent_encode(&token));
            socket(ep, url, None).await
        }
        Auth::Password { user, password } => {
            let body = serde_json::json!({"provider": "basic", "username": user, "password": password}).to_string();
            drop(password);
            let login = request(ep, "/auth/password-login", &[("Content-Type", "application/json")], body.as_bytes())
                .await
                .map_err(io_reason)?;
            drop(body);
            if let Some(reason) = refused(login.status, true) {
                return Err(reason);
            }
            let ok = serde_json::from_slice::<serde_json::Value>(&login.body)
                .ok()
                .and_then(|v| v.get("ok").and_then(serde_json::Value::as_bool))
                == Some(true);
            if !ok {
                return Err("ユーザー名かパスワードが違います".into());
            }
            let cookie = login
                .header_values("set-cookie")
                .filter_map(|c| c.split(';').next())
                .map(str::trim)
                .filter(|c| c.contains('='))
                .collect::<Vec<_>>()
                .join("; ");
            let ticket = request(ep, "/api/webapp/socket-ticket?socket=gateway", &[("Cookie", &cookie)], b"")
                .await
                .map_err(io_reason)?;
            if let Some(reason) = refused(ticket.status, false) {
                return Err(reason);
            }
            let ticket = serde_json::from_slice::<serde_json::Value>(&ticket.body)
                .ok()
                .and_then(|v| v.get("ticket").and_then(serde_json::Value::as_str).map(str::to_string))
                .filter(|t| valid_ticket(t))
                .ok_or_else(|| "接続用のチケットを受け取れませんでした".to_string())?;
            socket(ep, format!("{}/api/ws", ep.socket_base()), Some(format!("{PROTOCOL}, {TICKET_PREFIX}{ticket}"))).await
        }
    }
}

/// Opens `/api/ws`. With `protocols`, the server must choose `hermes-gateway-v1`.
async fn socket(ep: &Endpoint, url: String, protocols: Option<String>) -> Result<Socket, String> {
    let bad = || "接続先を読み取れません".to_string();
    let mut req = url.into_client_request().map_err(|_| bad())?;
    if let Some(protocols) = &protocols {
        req.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_str(protocols).map_err(|_| bad())?);
    }
    req.headers_mut().insert("Origin", HeaderValue::from_str(&ep.origin()).map_err(|_| bad())?);
    let conn = connect(ep).await.map_err(io_reason)?;
    let config = WebSocketConfig::default().max_message_size(Some(FRAME_LIMIT)).max_frame_size(Some(FRAME_LIMIT));
    let handshake = tokio_tungstenite::client_async_with_config(req, conn, Some(config));
    let (socket, response) = tokio::time::timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| "サーバーが時間内に応答しませんでした".to_string())?
        .map_err(|e| match e {
            tokio_tungstenite::tungstenite::Error::Http(r) if r.status().as_u16() == 401 || r.status().as_u16() == 403 => {
                "Gateway に接続を拒否されました。トークンかサインインを確かめてください".to_string()
            }
            tokio_tungstenite::tungstenite::Error::Http(r) => format!("Gateway の接続を開けませんでした（HTTP {}）", r.status().as_u16()),
            tokio_tungstenite::tungstenite::Error::Protocol(p) => format!("Gateway の接続を開けませんでした（{p}）"),
            _ => "Gateway の接続を開けませんでした".to_string(),
        })?;
    let chosen = response.headers().get("Sec-WebSocket-Protocol").and_then(|v| v.to_str().ok());
    if protocols.is_some() && chosen != Some(PROTOCOL) {
        return Err("この Gateway は hermes-gateway-v1 に対応していません".into());
    }
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_origins_and_bare_hosts_are_accepted() {
        let ep = Endpoint::parse("hermes.example.com").unwrap();
        assert_eq!(ep.origin(), "https://hermes.example.com");
        let ep = Endpoint::parse("https://Hermes.Example.com:8443/").unwrap();
        assert_eq!(ep.origin(), "https://hermes.example.com:8443");
        assert_eq!(ep.socket_base(), "wss://hermes.example.com:8443");
    }

    #[test]
    fn plain_http_only_reaches_this_computer() {
        let ep = Endpoint::parse("http://127.0.0.1:9321").unwrap();
        assert!(!ep.secure);
        assert_eq!(ep.socket_base(), "ws://127.0.0.1:9321");
        assert_eq!(Endpoint::parse("http://[::1]:9321").unwrap().dial_host(), "::1");
        assert!(Endpoint::parse("http://192.168.1.5:9321").is_err());
        assert!(Endpoint::parse("http://hermes.example.com").is_err());
    }

    #[test]
    fn paths_queries_and_credentials_are_refused() {
        for bad in ["https://h.example.com/chat", "https://h.example.com/?x=1", "https://u:p@h.example.com", "ftp://h", ""] {
            assert!(Endpoint::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn responses_are_parsed_with_and_without_chunking() {
        let r = parse_response(b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1; Path=/\r\nSet-Cookie: b=2\r\n\r\n{\"ok\":true}").unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.header_values("set-cookie").count(), 2);
        assert_eq!(r.body, b"{\"ok\":true}");
        let r = parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n2\r\nef\r\n0\r\n\r\n").unwrap();
        assert_eq!(r.body, b"abcdef");
        assert!(parse_response(b"garbage").is_none());
    }

    #[test]
    fn tickets_are_checked_before_use() {
        assert!(valid_ticket("abc-DEF_1.2~3"));
        assert!(!valid_ticket(""));
        assert!(!valid_ticket("a b"));
        assert!(!valid_ticket("a,hermes-gateway-v1"));
    }

    #[test]
    fn redirects_and_rate_limits_are_refused() {
        assert!(refused(200, true).is_none());
        assert!(refused(302, true).unwrap().contains("転送"));
        assert!(refused(429, false).unwrap().contains("試行"));
        assert!(refused(401, true).unwrap().contains("パスワード"));
    }
}
