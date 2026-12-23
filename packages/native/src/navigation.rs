//! Where the web view of a connected app may go.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::Url;

/// Keeps a window on its server, except while a sign-in provider has it.
pub struct Navigation {
    server: Url,
    signing_in: AtomicBool,
}

impl Navigation {
    #[must_use]
    pub fn new(server: &Url) -> Self {
        Self {
            server: server.clone(),
            signing_in: AtomicBool::new(false),
        }
    }

    /// A provider's address names the page on this server to return to. From there the provider
    /// may use pages of its own until it does.
    pub fn allows(&self, next: &Url) -> bool {
        if next.origin() == self.server.origin() {
            self.signing_in.store(false, Ordering::Relaxed);
            return true;
        }
        if next.scheme() != "https" {
            return false;
        }
        let returns = next.query_pairs().any(|(_, value)| {
            Url::parse(&value).is_ok_and(|url| url.origin() == self.server.origin())
        });
        if returns {
            self.signing_in.store(true, Ordering::Relaxed);
        }
        returns || self.signing_in.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use tauri::Url;

    use crate::navigation::Navigation;

    const PROVIDER: &str = "https://auth.example.com/authorize?redirect_uri=https%3A%2F%2Fmilestones.example.com%2Fauth%2Fcallback";

    fn url(value: &str) -> Url {
        Url::parse(value).expect("address")
    }

    #[test]
    fn stays_on_the_server() {
        let navigation = Navigation::new(&url("https://milestones.example.com"));
        assert!(navigation.allows(&url("https://milestones.example.com/#/projects")));
        for other in [
            "https://example.com/",
            "https://milestones.example.com:8443/",
            "https://example.com/?next=https://milestones.example.com.example.com/",
            "http://auth.example.com/?rd=https://milestones.example.com/",
        ] {
            assert!(!navigation.allows(&url(other)), "allowed {other}");
        }
    }

    #[test]
    fn follows_a_provider_until_it_returns() {
        let navigation = Navigation::new(&url("https://milestones.example.com"));
        let consent = url("https://auth.example.com/consent");
        assert!(!navigation.allows(&consent));
        assert!(navigation.allows(&url(PROVIDER)));
        assert!(navigation.allows(&consent));
        assert!(!navigation.allows(&url("http://auth.example.com/consent")));
        assert!(navigation.allows(&url("https://milestones.example.com/auth/callback?code=1")));
        assert!(!navigation.allows(&consent));
    }
}
