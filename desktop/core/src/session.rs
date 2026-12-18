//! The saved sign-in: which server and account, and the session cookies. Never the password.
//!
//! Where it is kept, and how it is encrypted, is the platform's part (a [`Vault`]): the Android
//! Keystore, Windows' data protection, or a file only its user can read.

use serde_json::{Value, json};

use crate::net::Cookies;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedLogin {
    /// As `Endpoint::origin` writes it.
    pub origin: String,
    pub user: String,
    /// Empty after signing out: the form is filled in, and asks for the password.
    pub cookies: Cookies,
}

impl SavedLogin {
    pub fn to_bytes(&self) -> Vec<u8> {
        let cookies: Vec<Value> = self
            .cookies
            .pairs()
            .iter()
            .map(|(n, v)| json!([n, v]))
            .collect();
        json!({"v": 1, "origin": self.origin, "user": self.user, "cookies": cookies})
            .to_string()
            .into_bytes()
    }

    /// `None` for anything that was not written by [`Self::to_bytes`] (another version included).
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(data).ok()?;
        if value.get("v")?.as_u64()? != 1 {
            return None;
        }
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        let cookies = value
            .get("cookies")?
            .as_array()?
            .iter()
            .filter_map(|pair| {
                Some((
                    pair.get(0)?.as_str()?.to_string(),
                    pair.get(1)?.as_str()?.to_string(),
                ))
            })
            .collect();
        Some(Self {
            origin: text("origin")?,
            user: text("user")?,
            cookies: Cookies::from_pairs(cookies),
        })
    }
}

/// One small blob kept between starts of the app.
pub trait Vault: std::fmt::Debug + Send + Sync {
    /// What [`Self::store`] kept last, or `None` when there is nothing or it cannot be read.
    fn load(&self) -> Option<Vec<u8>>;
    fn store(&self, data: &[u8]) -> Result<(), String>;
    /// Removes what is kept. Nothing kept is not an error.
    fn clear(&self) -> Result<(), String>;
}

/// [`Vault::clear`] for a file.
pub fn remove_file(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("保存した状態を消せませんでした（{}）", e.kind()))
        }
        _ => Ok(()),
    }
}

/// The profile chosen on one server and account, when it is not the server's default: its name,
/// as [`chosen_profile`] reads it back. The app writes it and what receives notifications reads it.
pub fn profile_choice(context: &str, name: &str) -> String {
    json!({"context": context, "name": name}).to_string()
}

/// The profile [`profile_choice`] kept for this server and account, if one was.
pub fn chosen_profile(data: &str, context: &str) -> Option<String> {
    let value: Value = serde_json::from_str(data).ok()?;
    let name = value.get("name")?.as_str().filter(|n| !n.is_empty())?;
    (value.get("context")?.as_str()? == context).then(|| name.to_string())
}

/// How a server and account are named where something is kept for them.
pub fn account_context(origin: &str, user: &str) -> String {
    format!("{origin}#user:{user}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_reads_back_as_written() {
        let login = SavedLogin {
            origin: "https://hermes.example.com".into(),
            user: "医者\"".into(),
            cookies: Cookies::from_pairs(vec![("hermes_session_at_1".into(), "a.b-c_d".into())]),
        };
        assert_eq!(SavedLogin::from_bytes(&login.to_bytes()), Some(login));
        for bad in [
            &b""[..],
            b"{}",
            b"{\"v\":2,\"origin\":\"o\",\"user\":\"u\",\"cookies\":[]}",
            b"not json",
        ] {
            assert_eq!(SavedLogin::from_bytes(bad), None);
        }
    }
}
