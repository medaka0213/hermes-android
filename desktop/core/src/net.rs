//! Reaching a Hermes Gateway: its origin, sign-in, and the `hermes-gateway-v1` socket.
//!
//! Two ways in, both from the Gateway's own contract:
//! * Webapp password sign-in: `/auth/password-login`, then a single-use
//!   `/api/webapp/socket-ticket`, then `/api/ws` with the ticket in `Sec-WebSocket-Protocol`.
//!   The password is sent once and never kept. The sign-in's session [`Cookies`] are: a later
//!   connection (and a later start of the app) asks for a new ticket with them.
//! * A session token read from a file (the loopback Webapp's `webapp/session-token`): `/api/ws?token=`.
//!   Only to a Gateway on this computer: a token in a URL can end up in a proxy's access log.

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
/// An image the Gateway serves is at most 8 MB, a third more as base64.
const MEDIA_BODY_LIMIT: u64 = 12 << 20;
/// Transcript pages are at most 2 MiB of JSON; leave room, as the Android client does.
const FRAME_LIMIT: usize = 16 << 20;
pub const TOKEN_LOOPBACK_ONLY: &str =
    "トークンでの接続は、この PC の Gateway（127.0.0.1 など）にだけ使えます";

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
        let full = if value.contains("://") {
            value.to_string()
        } else {
            format!("https://{value}")
        };
        let url = url::Url::parse(&full).map_err(|_| "URL を読み取れません".to_string())?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("URL にユーザー名やパスワードを含めないでください".into());
        }
        if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
            return Err(
                "パスのないサーバーの URL（例: https://hermes.example.com）を入力してください"
                    .into(),
            );
        }
        let host = url
            .host_str()
            .ok_or_else(|| "ホスト名がありません".to_string())?
            .to_ascii_lowercase();
        let secure =
            match url.scheme() {
                "https" => true,
                "http" if is_loopback(&host) => false,
                "http" => return Err(
                    "HTTP はこの PC 内（127.0.0.1）にだけ使えます。HTTPS の URL を入力してください"
                        .into(),
                ),
                _ => return Err("https:// で始まる URL を入力してください".into()),
            };
        let port = url
            .port_or_known_default()
            .ok_or_else(|| "ポート番号を読み取れません".to_string())?;
        Ok(Self { secure, host, port })
    }

    fn default_port(&self) -> u16 {
        if self.secure { 443 } else { 80 }
    }

    fn authority(&self) -> String {
        if self.port == self.default_port() {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn is_loopback(&self) -> bool {
        is_loopback(&self.host)
    }

    pub fn origin(&self) -> String {
        format!(
            "{}://{}",
            if self.secure { "https" } else { "http" },
            self.authority()
        )
    }

    fn socket_base(&self) -> String {
        format!(
            "{}://{}",
            if self.secure { "wss" } else { "ws" },
            self.authority()
        )
    }

    fn dial_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }
}

pub enum Auth {
    Token(String),
    Password {
        user: String,
        password: String,
    },
    /// The cookies of an earlier password sign-in.
    Session(Cookies),
}

/// The session cookies of one Webapp sign-in: names and values, without their attributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cookies(Vec<(String, String)>);

impl Cookies {
    pub fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        let mut cookies = Self::default();
        for (name, value) in pairs {
            cookies.set(&name, &value);
        }
        cookies
    }

    pub fn pairs(&self) -> &[(String, String)] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Stores, replaces or (with an empty value) removes a cookie. A name or value that could not
    /// go back into a `Cookie` header is ignored.
    fn set(&mut self, name: &str, value: &str) {
        let clean = |s: &str| !s.bytes().any(|b| b.is_ascii_control() || b == b';');
        if name.is_empty() || name.contains('=') || !clean(name) || !clean(value) {
            return;
        }
        self.0.retain(|(n, _)| n != name);
        if !value.is_empty() && value != "\"\"" && self.0.len() < 24 {
            self.0.push((name.to_string(), value.to_string()));
        }
    }

    /// Applies one `Set-Cookie` header. `Max-Age=0` (or less) removes the cookie.
    fn apply(&mut self, header: &str) {
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
            return;
        };
        let expired = parts.any(|attr| {
            attr.split_once('=').is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("max-age")
                    && v.trim().parse::<i64>().is_ok_and(|age| age <= 0)
            })
        });
        self.set(name.trim(), if expired { "" } else { value.trim() });
    }

    fn header(&self) -> String {
        self.0
            .iter()
            .map(|(n, v)| format!("{n}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Why a connection was not opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The server wants a sign-in: a wrong password, or a session that is over.
    SignIn(String),
    /// Anything else: trying again later may work.
    Failed(String),
}

impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

/// An open socket, and the session cookies to connect with next time (none for a token).
pub struct Opened {
    pub socket: Socket,
    pub cookies: Option<Cookies>,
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
    let tcp = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((ep.dial_host(), ep.port)),
    )
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect"))??;
    tcp.set_nodelay(true)?;
    if !ep.secure {
        return Ok(Box::new(tcp));
    }
    let name = rustls::pki_types::ServerName::try_from(ep.dial_host().to_string())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "server name"))?;
    let stream = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio_rustls::TlsConnector::from(tls()).connect(name, tcp),
    )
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
        self.headers
            .iter()
            .filter(move |(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn crlf(data: &[u8]) -> Option<usize> {
    data.windows(2).position(|w| w == b"\r\n")
}

/// The body of a chunked message, or `None` until the last chunk, any trailer fields and the closing
/// empty line have all arrived.
fn decode_chunked(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = crlf(data)?;
        let size_text = std::str::from_utf8(&data[..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        data = &data[line_end + 2..];
        if size == 0 {
            loop {
                let end = crlf(data)?;
                if end == 0 {
                    return Some(out);
                }
                data = &data[end + 2..];
            }
        }
        if data.len() < size + 2 || &data[size..size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

/// Parses a whole response. `closed` says the server ended the connection cleanly, which is the end of
/// a body sent with neither `Content-Length` nor chunking. `None` for a malformed or cut-off response.
pub fn parse_response(raw: &[u8], closed: bool) -> Option<Response> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let rest = &raw[split + 4..];
    let value = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    let body =
        if value("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            decode_chunked(rest)?
        } else if let Some(length) = value("content-length") {
            let length: usize = length.parse().ok()?;
            rest.get(..length)?.to_vec()
        } else if closed {
            rest.to_vec()
        } else {
            return None;
        };
    Some(Response {
        status,
        headers,
        body,
    })
}

/// One HTTP/1.1 exchange on its own connection. Redirects are never followed.
async fn request(
    ep: &Endpoint,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> io::Result<Response> {
    exchange(ep, "POST", path, headers, body, HTTP_BODY_LIMIT).await
}

/// [`request`] with its method and the most of a reply that is read.
async fn exchange(
    ep: &Endpoint,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    limit: u64,
) -> io::Result<Response> {
    let mut conn = connect(ep).await?;
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nAccept: application/json\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n",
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
        let closed = match (&mut conn).take(limit + 1).read_to_end(&mut raw).await {
            // Past the limit the reply is cut off, not ended.
            Ok(_) => raw.len() as u64 <= limit,
            // A server may close without TLS close_notify: whether the reply is whole is then up to
            // its Content-Length or chunking, never the end of the stream.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => false,
            Err(e) => return Err(e),
        };
        parse_response(&raw, closed)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "http"))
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

fn refused(status: u16, signing_in: bool) -> Option<Refusal> {
    let failed = |reason: &str| Some(Refusal::Failed(reason.into()));
    match status {
        200 => None,
        429 => failed("試行が多すぎます。しばらく待ってからやり直してください"),
        401 | 403 if signing_in => Some(Refusal::SignIn("ユーザー名かパスワードが違います".into())),
        401 | 403 => Some(Refusal::SignIn(
            "サインインの有効期限が切れました。もう一度サインインしてください".into(),
        )),
        300..=399 => {
            failed("サーバーが別の場所へ転送しようとしました。Webapp の URL を確かめてください")
        }
        _ => failed("サーバーでエラーが起きました"),
    }
}

fn valid_ticket(ticket: &str) -> bool {
    !ticket.is_empty()
        && ticket.len() <= 4096
        && ticket
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.~-".contains(&b))
}

fn percent_encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// The bytes of an image on the Gateway's machine, as a reply's `MEDIA:` line names it. The
/// server serves only images from its own media folders.
pub async fn media(ep: &Endpoint, auth: &Auth, path: &str) -> Result<Vec<u8>, String> {
    let header = match auth {
        Auth::Session(cookies) => ("Cookie", cookies.header()),
        Auth::Token(token) if ep.is_loopback() => ("X-Hermes-Session-Token", token.clone()),
        _ => return Err(TOKEN_LOOPBACK_ONLY.into()),
    };
    let target = format!("/api/media?path={}", percent_encode(path));
    let reply = exchange(
        ep,
        "GET",
        &target,
        &[(header.0, &header.1)],
        b"",
        MEDIA_BODY_LIMIT,
    )
    .await
    .map_err(io_reason)?;
    match reply.status {
        200 => {}
        401 => {
            return Err("サインインの有効期限が切れました。もう一度サインインしてください".into());
        }
        403 => return Err("この画像は、サーバーが開くことを許した場所にありません".into()),
        404 => return Err("画像が見つかりません".into()),
        413 => return Err("画像が大きすぎます（8 MB まで）".into()),
        _ => return Err("画像を読み込めませんでした".into()),
    }
    let value: serde_json::Value =
        serde_json::from_slice(&reply.body).map_err(|_| "画像を読み込めませんでした")?;
    let data = value
        .get("data_url")
        .and_then(serde_json::Value::as_str)
        .and_then(|url| url.split_once(";base64,"));
    let bytes = data
        .filter(|(kind, _)| kind.starts_with("data:image/"))
        .and_then(|(_, encoded)| base64(encoded));
    bytes.ok_or_else(|| "画像を読み込めませんでした".to_string())
}

/// Standard base64, padded or not; `None` for anything else.
pub(crate) fn base64(encoded: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(encoded.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0);
    for byte in encoded.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = (held << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Signs in if needed and opens the Gateway socket.
pub async fn open(ep: &Endpoint, auth: Auth) -> Result<Opened, Refusal> {
    match auth {
        Auth::Token(token) => {
            if !ep.is_loopback() {
                return Err(Refusal::Failed(TOKEN_LOOPBACK_ONLY.into()));
            }
            // The loopback `?token=` path predates the subprotocols: it answers without choosing one.
            let url = format!(
                "{}/api/ws?token={}",
                ep.socket_base(),
                percent_encode(&token)
            );
            let socket = socket(ep, url, None)
                .await
                .map_err(|e| Refusal::Failed(e.reason))?;
            Ok(Opened {
                socket,
                cookies: None,
            })
        }
        Auth::Password { user, password } => {
            let cookies = sign_in(ep, user, password).await?;
            open_session(ep, cookies).await
        }
        Auth::Session(cookies) => open_session(ep, cookies).await,
    }
}

/// Sends the password once and gives the session cookies the server set for it.
async fn sign_in(ep: &Endpoint, user: String, password: String) -> Result<Cookies, Refusal> {
    let body = serde_json::json!({"provider": "basic", "username": user, "password": password})
        .to_string();
    drop(password);
    let login = request(
        ep,
        "/auth/password-login",
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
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
        return Err(Refusal::SignIn("ユーザー名かパスワードが違います".into()));
    }
    let mut cookies = Cookies::default();
    for header in login.header_values("set-cookie") {
        cookies.apply(header);
    }
    Ok(cookies)
}

/// Asks for a single-use ticket with the session cookies and opens the socket with it.
///
/// A socket refused right after its ticket was issued is tried once more with a new one. If the
/// session ended in between, asking for that ticket says so and a sign-in is wanted; otherwise the
/// refusal is something else (a proxy's origin rule), and the session is not thrown away for it.
async fn open_session(ep: &Endpoint, mut cookies: Cookies) -> Result<Opened, Refusal> {
    let mut retried = false;
    loop {
        let ticket = socket_ticket(ep, &mut cookies).await?;
        let protocols = format!("{PROTOCOL}, {TICKET_PREFIX}{ticket}");
        match socket(ep, format!("{}/api/ws", ep.socket_base()), Some(protocols)).await {
            Ok(socket) => {
                return Ok(Opened {
                    socket,
                    cookies: Some(cookies),
                });
            }
            Err(e) if e.unauthorized && !retried => retried = true,
            Err(e) => return Err(Refusal::Failed(e.reason)),
        }
    }
}

/// One ticket. The server renews a lapsed access token on the way, so the cookies it sends back
/// are kept.
async fn socket_ticket(ep: &Endpoint, cookies: &mut Cookies) -> Result<String, Refusal> {
    let ticket = request(
        ep,
        "/api/webapp/socket-ticket?socket=gateway",
        &[("Cookie", &cookies.header())],
        b"",
    )
    .await
    .map_err(io_reason)?;
    for header in ticket.header_values("set-cookie") {
        cookies.apply(header);
    }
    if let Some(reason) = refused(ticket.status, false) {
        return Err(reason);
    }
    let ticket = serde_json::from_slice::<serde_json::Value>(&ticket.body)
        .ok()
        .and_then(|v| {
            v.get("ticket")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .filter(|t| valid_ticket(t))
        .ok_or_else(|| "接続用のチケットを受け取れませんでした".to_string())?;
    Ok(ticket)
}

/// Ends the sign-in on the server, so the cookies kept or copied elsewhere stop working.
pub async fn sign_out(ep: &Endpoint, cookies: Cookies) -> Result<(), String> {
    if cookies.is_empty() {
        return Ok(());
    }
    let reply = request(ep, "/auth/logout", &[("Cookie", &cookies.header())], b"")
        .await
        .map_err(io_reason)?;
    // The logout answers with a redirect to the login page.
    match reply.status {
        200..=399 => Ok(()),
        _ => Err("サーバーでログアウトできませんでした".into()),
    }
}

/// Why the socket did not open.
struct SocketError {
    reason: String,
    /// The server refused who is asking (HTTP 401 or 403).
    unauthorized: bool,
}

impl From<String> for SocketError {
    fn from(reason: String) -> Self {
        Self {
            reason,
            unauthorized: false,
        }
    }
}

fn handshake_error(error: tokio_tungstenite::tungstenite::Error) -> SocketError {
    use tokio_tungstenite::tungstenite::Error;
    let reason = match error {
        Error::Http(r) if matches!(r.status().as_u16(), 401 | 403) => {
            let reason = "Gateway に接続を拒否されました。トークンかサインインを確かめてください"
                .to_string();
            return SocketError {
                reason,
                unauthorized: true,
            };
        }
        Error::Http(r) => format!(
            "Gateway の接続を開けませんでした（HTTP {}）",
            r.status().as_u16()
        ),
        Error::Protocol(p) => format!("Gateway の接続を開けませんでした（{p}）"),
        _ => "Gateway の接続を開けませんでした".to_string(),
    };
    reason.into()
}

/// Opens `/api/ws`. With `protocols`, the server must choose `hermes-gateway-v1`.
async fn socket(
    ep: &Endpoint,
    url: String,
    protocols: Option<String>,
) -> Result<Socket, SocketError> {
    let bad = || "接続先を読み取れません".to_string();
    let mut req = url.into_client_request().map_err(|_| bad())?;
    if let Some(protocols) = &protocols {
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(protocols).map_err(|_| bad())?,
        );
    }
    req.headers_mut().insert(
        "Origin",
        HeaderValue::from_str(&ep.origin()).map_err(|_| bad())?,
    );
    let conn = connect(ep).await.map_err(io_reason)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(FRAME_LIMIT))
        .max_frame_size(Some(FRAME_LIMIT));
    let handshake = tokio_tungstenite::client_async_with_config(req, conn, Some(config));
    let (socket, response) = tokio::time::timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| "サーバーが時間内に応答しませんでした".to_string())?
        .map_err(handshake_error)?;
    let chosen = response
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok());
    if protocols.is_some() && chosen != Some(PROTOCOL) {
        return Err("この Gateway は hermes-gateway-v1 に対応していません"
            .to_string()
            .into());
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
        assert_eq!(
            Endpoint::parse("http://[::1]:9321").unwrap().dial_host(),
            "::1"
        );
        assert!(Endpoint::parse("http://192.168.1.5:9321").is_err());
        assert!(Endpoint::parse("http://hermes.example.com").is_err());
    }

    #[test]
    fn paths_queries_and_credentials_are_refused() {
        for bad in [
            "https://h.example.com/chat",
            "https://h.example.com/?x=1",
            "https://u:p@h.example.com",
            "ftp://h",
            "",
        ] {
            assert!(Endpoint::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn responses_are_parsed_with_and_without_chunking() {
        let r = parse_response(
            b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1; Path=/\r\nSet-Cookie: b=2\r\n\r\n{\"ok\":true}",
            true,
        )
        .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.header_values("set-cookie").count(), 2);
        assert_eq!(r.body, b"{\"ok\":true}");
        let r = parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n2\r\nef\r\n0\r\n\r\n", false).unwrap();
        assert_eq!(r.body, b"abcdef");
        let r = parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\nX-Trace: 1\r\n\r\n", false).unwrap();
        assert_eq!(r.body, b"ok", "trailer fields before the end");
        assert!(parse_response(b"garbage", true).is_none());
    }

    #[test]
    fn cut_off_responses_are_refused() {
        // Shorter than Content-Length, even when the stream ended.
        assert!(
            parse_response(
                b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{\"ok\":true}",
                true
            )
            .is_none()
        );
        // A whole Content-Length body needs no clean close (TLS without close_notify).
        let r = parse_response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
            false,
        )
        .unwrap();
        assert_eq!(r.body, b"{\"ok\":true}");
        // A body with no length ends only with a clean close.
        assert!(parse_response(b"HTTP/1.1 200 OK\r\n\r\n{\"ok\":true}", false).is_none());
        // Chunked: no closing empty line, or a chunk not followed by CRLF.
        assert!(
            parse_response(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n",
                true
            )
            .is_none()
        );
        assert!(
            parse_response(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nokXX0\r\n\r\n",
                true
            )
            .is_none()
        );
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n", true).is_none());
    }

    /// Answers each request on `127.0.0.1` with the next of `replies`, and gives the request
    /// lines seen.
    async fn server(
        replies: &'static [&'static str],
    ) -> (Endpoint, tokio::task::JoinHandle<Vec<String>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ep = Endpoint::parse(&format!(
            "http://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let seen = tokio::spawn(async move {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let n = conn.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    head.extend_from_slice(&chunk[..n]);
                }
                seen.push(
                    String::from_utf8_lossy(&head)
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                );
                conn.write_all(reply.as_bytes()).await.unwrap();
                conn.shutdown().await.unwrap();
            }
            seen
        });
        (ep, seen)
    }

    const TICKET: &str = "HTTP/1.1 200 OK\r\nContent-Length: 14\r\n\r\n{\"ticket\":\"t\"}";
    const REFUSED: &str = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
    const EXPIRED: &str = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n";

    fn session() -> Auth {
        Auth::Session(Cookies::from_pairs(vec![("at".into(), "1".into())]))
    }

    #[tokio::test]
    async fn a_refused_socket_asks_once_more_and_wants_a_sign_in_only_when_the_session_is_over() {
        // Refused twice with tickets still given: not the session's fault.
        let (ep, seen) = server(&[TICKET, REFUSED, TICKET, REFUSED]).await;
        assert!(matches!(
            open(&ep, session()).await,
            Err(Refusal::Failed(_))
        ));
        assert_eq!(seen.await.unwrap().len(), 4);
        // The session ended between the ticket and the socket: the next ticket says so.
        let (ep, seen) = server(&[TICKET, REFUSED, EXPIRED]).await;
        assert!(matches!(
            open(&ep, session()).await,
            Err(Refusal::SignIn(_))
        ));
        assert_eq!(seen.await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_token_is_never_sent_beyond_this_computer() {
        let ep = Endpoint::parse("https://hermes.example.com").unwrap();
        assert!(!ep.is_loopback());
        let refused = open(&ep, Auth::Token("t".into())).await.err();
        assert_eq!(refused, Some(Refusal::Failed(TOKEN_LOOPBACK_ONLY.into())));
        assert!(
            Endpoint::parse("http://localhost:9120")
                .unwrap()
                .is_loopback()
        );
    }

    #[tokio::test]
    async fn an_image_is_read_with_the_session_and_its_path_quoted() {
        const FOUND: &str = "HTTP/1.1 200 OK\r\nContent-Length: 49\r\n\r\n{\"data_url\":\"data:image/png;base64,iVBORw0KGgo=\"}";
        const OUTSIDE: &str = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
        let (ep, seen) = server(&[FOUND, OUTSIDE]).await;
        assert_eq!(
            media(&ep, &session(), "C:\\h e\\a.png").await.unwrap(),
            b"\x89PNG\r\n\x1a\n"
        );
        assert!(
            media(&ep, &session(), "/etc/a.png")
                .await
                .unwrap_err()
                .contains("許した場所")
        );
        assert_eq!(
            seen.await.unwrap()[0],
            "GET /api/media?path=C%3A%5Ch+e%5Ca.png HTTP/1.1"
        );
        assert_eq!(base64("TWE="), Some(b"Ma".to_vec()));
        assert_eq!(base64("a b"), None);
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
        assert!(matches!(refused(302, true), Some(Refusal::Failed(m)) if m.contains("転送")));
        assert!(matches!(refused(429, false), Some(Refusal::Failed(m)) if m.contains("試行")));
        assert!(matches!(refused(401, true), Some(Refusal::SignIn(m)) if m.contains("パスワード")));
        assert!(matches!(refused(403, false), Some(Refusal::SignIn(m)) if m.contains("期限")));
    }

    #[test]
    fn set_cookie_headers_are_kept_replaced_and_removed() {
        let mut jar = Cookies::default();
        jar.apply("hermes_session_at_1=abc; HttpOnly; Max-Age=43200; Path=/; SameSite=lax");
        jar.apply("hermes_session_rt_1=def; HttpOnly; Max-Age=2592000; Path=/");
        jar.apply("hermes_session_at_1=ghi; Path=/");
        assert_eq!(
            jar.header(),
            "hermes_session_rt_1=def; hermes_session_at_1=ghi"
        );
        jar.apply("hermes_session_rt_1=\"\"; Max-Age=0; Path=/");
        jar.apply("hermes_session_at_1=x; max-age=-1");
        assert!(jar.is_empty());
        jar.apply("no-equals-sign; Path=/");
        jar.apply("=value");
        assert!(jar.is_empty());
        // Nothing that would end the header early goes back out.
        jar.apply("a=b\r\nX-Injected: 1");
        assert!(jar.is_empty());
        assert_eq!(
            Cookies::from_pairs(vec![("a".into(), "1".into()), ("a".into(), "2".into())]).header(),
            "a=2"
        );
    }
}
