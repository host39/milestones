use rsauth::base64url::{decode, encode};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::routes::mcp::oauth::Refusal;

const PREFIX: &str = "mmc1.";
const MAX_NAME: usize = 50;
const MAX_REDIRECTS: usize = 5;
const MAX_REDIRECT: usize = 512;
const UNNAMED: &str = "AI client";

/// A registration request of RFC 7591. Other metadata is ignored.
#[derive(Deserialize)]
pub(super) struct Registration {
    client_name: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: Option<String>,
}

/// Registration is open to everyone, so the client ID holds the registration itself and the
/// server stores nothing. Neither value proves who the client is.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Client {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "r")]
    pub redirects: Vec<String>,
}

impl Client {
    pub fn register(input: Registration) -> Result<Self, Refusal> {
        if input
            .token_endpoint_auth_method
            .is_some_and(|method| method != "none")
        {
            return Err(Refusal(
                "invalid_client_metadata",
                "Only public clients can register. Use token_endpoint_auth_method none.",
            ));
        }
        let name: String = input
            .client_name
            .unwrap_or_default()
            .chars()
            .filter(|letter| printable(*letter))
            .take(MAX_NAME)
            .collect();
        let client = Self {
            name: match name.trim() {
                "" => UNNAMED.to_owned(),
                name => name.to_owned(),
            },
            redirects: input.redirect_uris,
        };
        if !client.valid() {
            return Err(Refusal(
                "invalid_redirect_uri",
                "Register 1 to 5 redirect URIs that use https, or http on a loopback address.",
            ));
        }
        Ok(client)
    }

    pub fn id(&self) -> String {
        let json = serde_json::to_vec(self).expect("text fields serialize");
        format!("{PREFIX}{}", encode(&json))
    }

    pub fn parse(id: &str) -> Option<Self> {
        let json = decode(id.strip_prefix(PREFIX)?)?;
        serde_json::from_slice::<Self>(&json)
            .ok()
            .filter(Self::valid)
    }

    fn valid(&self) -> bool {
        (1..=MAX_NAME).contains(&self.name.len())
            && self.name.chars().all(printable)
            && (1..=MAX_REDIRECTS).contains(&self.redirects.len())
            && self.redirects.iter().all(|uri| allowed(uri))
    }

    /// Find a registered redirect. Native apps pick a free loopback port each time (RFC 8252).
    pub fn redirect(&self, uri: &str) -> Option<Url> {
        let asked = Url::parse(uri).ok()?;
        let known = self.redirects.iter().any(|registered| {
            registered == uri
                || allowed(uri)
                    && asked.scheme() == "http"
                    && without_port(registered).is_some_and(|url| Some(url) == without_port(uri))
        });
        known.then_some(asked)
    }
}

fn printable(letter: char) -> bool {
    letter.is_ascii_graphic() || letter == ' '
}

fn without_port(uri: &str) -> Option<Url> {
    let mut url = Url::parse(uri).ok()?;
    url.set_port(None).ok()?;
    Some(url)
}

fn allowed(uri: &str) -> bool {
    Url::parse(uri).is_ok_and(|url| {
        uri.len() <= MAX_REDIRECT
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && (url.scheme() == "https" || url.scheme() == "http" && loopback(&url))
    })
}

pub(super) fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(redirects: &[&str]) -> Registration {
        Registration {
            client_name: Some("  Plan\u{202e}ner\n".into()),
            redirect_uris: redirects.iter().map(ToString::to_string).collect(),
            token_endpoint_auth_method: None,
        }
    }

    #[test]
    fn client_ids_hold_only_valid_registrations() {
        let redirects = [
            "https://client.example.com/callback",
            "http://127.0.0.1/done",
        ];
        let client = Client::register(registration(&redirects)).expect("valid registration");
        assert_eq!(client.name, "Planner");
        assert_eq!(Client::parse(&client.id()), Some(client));

        let forged = Client {
            name: "Planner".into(),
            redirects: vec!["http://client.example.com/callback".into()],
        };
        assert_eq!(Client::parse(&forged.id()), None);
        for id in ["", "mmc1.", "mmc1.e30", "other"] {
            assert_eq!(Client::parse(id), None);
        }
        for uri in [
            "http://client.example.com/callback",
            "javascript:alert(1)",
            "https://:secret@client.example.com/callback",
            "https://client.example.com/callback#part",
            "com.example.app:/callback",
        ] {
            assert!(Client::register(registration(&[uri])).is_err(), "{uri}");
        }
        assert!(Client::register(registration(&[])).is_err());
    }

    #[test]
    fn redirects_match_exactly_except_for_a_loopback_port() {
        let redirects = [
            "https://client.example.com/callback",
            "http://127.0.0.1/done",
        ];
        let client = Client::register(registration(&redirects)).expect("valid registration");
        for uri in [redirects[0], redirects[1], "http://127.0.0.1:53111/done"] {
            assert!(client.redirect(uri).is_some(), "{uri}");
        }
        for uri in [
            "https://client.example.com/other",
            "https://client.example.com:8443/callback",
            "https://client.example.com/callback?next=1",
            "http://127.0.0.1:53111/other",
            "http://localhost:53111/done",
            "https://127.0.0.1/done",
        ] {
            assert!(client.redirect(uri).is_none(), "{uri}");
        }
    }
}
