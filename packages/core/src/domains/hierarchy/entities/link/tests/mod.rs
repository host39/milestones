use super::*;

const BASE: &str = "https://example.com/suite/taskies";

fn link(server: &str, id: &str) -> DomainResult<AppLink> {
    AppLink::new(LinkApp::Taskies, server.to_owned(), id.to_owned())
}

#[test]
fn preserves_exact_app_path_and_remote_identity() -> DomainResult<()> {
    for name in ["taskies", "habits", "milestones"] {
        let app = name.parse::<LinkApp>()?;
        let item = AppLink::new(app, BASE.into(), " ID/履歴 ".into())?;
        assert_eq!(item.app().as_str(), name);
        assert_eq!(item.server(), BASE);
        assert_eq!(item.id(), " ID/履歴 ");
    }
    for name in ["Taskies", "habits ", "", "other"] {
        assert!(name.parse::<LinkApp>().is_err());
    }
    Ok(())
}

#[test]
fn accepts_only_canonical_peer_bases() {
    for server in [
        "https://example.com",
        "https://example.com:8443/base%20path",
        "http://localhost:3000",
        "http://127.0.0.1/api",
        "http://[::1]",
    ] {
        assert!(link(server, "a").is_ok(), "{server}");
    }
    for server in [
        "http://example.com",
        "http://localhost.example.com",
        "http://127.0.0.2",
        "https://user:private@example.com",
        "https://example.com?key=private",
        "https://example.com#private",
        "https://example.com/",
        "https://example.com/base/",
        "https://EXAMPLE.com",
        "https://example.com:443",
        "https://example.com/path/../base",
        "file:///path",
        "invalid",
    ] {
        let error = link(server, "a").unwrap_err();
        assert_eq!(error.code(), "VALIDATION_ERROR");
        assert!(!format!("{error:?}").contains("private"));
    }
    let longest = format!("{BASE}/{}", "a".repeat(2048 - BASE.len() - 1));
    assert!(link(&longest, "a").is_ok());
    assert!(link(&format!("{longest}b"), "a").is_err());
}

#[test]
fn ids_count_characters_and_reject_controls() {
    assert!(link(BASE, &"履".repeat(200)).is_ok());
    assert!(link(BASE, &"履".repeat(201)).is_err());
    for id in ["", "  ", "\u{2003}", "a\nb", "a\0b", "a\u{85}"] {
        assert!(link(BASE, id).is_err());
    }
}

#[test]
fn unlink_matches_only_the_exact_triple() -> DomainResult<()> {
    let mut links = AppLinks::default();
    let first = link(BASE, "a")?;
    let other = [
        link(BASE, "A")?,
        link("https://example.com/other", "a")?,
        AppLink::new(LinkApp::Habits, BASE.into(), "a".into())?,
    ];
    links.insert(first.clone())?;
    for item in &other {
        links.insert(item.clone())?;
    }
    assert!(links.insert(first.clone()).is_err());
    assert!(links.unlink(&first));
    assert!(!links.unlink(&first));
    assert_eq!(links.as_slice(), &other);
    Ok(())
}

#[test]
fn refuses_overflow_without_discarding_existing_references() -> DomainResult<()> {
    let mut links = AppLinks::default();
    for n in 0..32 {
        links.insert(link(BASE, &n.to_string())?)?;
    }
    let before = links.clone();
    assert!(links.insert(link(BASE, "next")?).is_err());
    assert_eq!(links, before);
    assert!(links.unlink(&link(BASE, "0")?));
    links.insert(link(BASE, "next")?)?;
    assert_eq!(links.as_slice().len(), 32);
    Ok(())
}
