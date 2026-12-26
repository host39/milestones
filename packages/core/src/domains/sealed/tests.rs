use super::*;

fn sealed() -> Sealed {
    Sealed::new("A".repeat(KID), "Zm9v".to_owned()).expect("sealed")
}

fn change(kind: RecordKind, version: i64, removed: bool) -> SealedChange {
    SealedChange {
        space: Uuid::nil(),
        expected_seq: None,
        history: Some(Uuid::now_v7()),
        kind,
        id: Uuid::nil(),
        version,
        content: sealed(),
        removed,
        file: None,
    }
}

#[test]
fn plaintext_is_not_a_sealed_record() {
    let kid = "A".repeat(KID);
    for (kid, data) in [
        (kid.as_str(), ""),
        (&kid, "{\"title\":\"Plan\"}"),
        (&kid, "two words"),
        ("short", "Zm9v"),
        (&"{".repeat(KID), "Zm9v"),
        (&kid, &"A".repeat(MAX_SEALED + 1)),
    ] {
        assert!(Sealed::new(kid.to_owned(), data.to_owned()).is_err());
    }
}

#[test]
fn an_editor_changes_work_but_not_the_project_around_it() {
    let may =
        |kind: RecordKind, version, removed| kind.editable(change(kind, version, removed).action());
    for kind in [
        RecordKind::Work,
        RecordKind::Comment,
        RecordKind::Attachment,
    ] {
        assert!(may(kind, 1, false));
        assert!(may(kind, 2, false));
        assert!(may(kind, 3, true));
    }
    assert!(may(RecordKind::Progress, 2, false));
    assert!(!may(RecordKind::Progress, 1, false));
    assert!(!may(RecordKind::Progress, 2, true));
    for action in [Action::Create, Action::Update, Action::Delete] {
        assert!(!RecordKind::Goal.editable(action));
        assert!(!RecordKind::Project.editable(action));
    }
    assert!(may(RecordKind::Dependency, 2, true));
    assert!(!may(RecordKind::Dependency, 1, false));
    for kind in [
        RecordKind::Field,
        RecordKind::View,
        RecordKind::Label,
        RecordKind::Chat,
        RecordKind::Inbox,
        RecordKind::WorkLinks,
    ] {
        assert!(!may(kind, 2, false));
    }
}
