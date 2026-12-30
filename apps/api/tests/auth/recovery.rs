use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{CONTENT_TYPE, COOKIE, ORIGIN, SET_COOKIE};
use axum::http::request::Builder;
use milestones_api::{AppDependencies, create_app};
use milestones_client::Engine;
use milestones_database::{DbPool, operations::migrate};
use rsauth::opaque::{Login, Registration, generate_setup};
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::testing::FakeMailer;
use rsauth::vault::{Header, Keys, OsRandom, RecoveryKey, Secret, new_id, unlock};
use rsauth::{
    AuthConfig, AuthMethod, EmailConfig, EncryptionConfig, Mail, RsAuth, base64url, bind_to_server,
    code_for_server,
};
use serde_json::{Value, json};

use crate::{
    ME, PASSWORD, Reply, SERVER, config, data, encrypted, login, projects, read, register, request,
    send, unauthorized,
};

const EMAIL: &str = "gardener@example.org";
const CSRF: &str = "x-milestones-csrf";
const FORGOT: &str = "/web/api/auth/password/forgot";
const RESET: &str = "/web/api/auth/password/reset";

fn browser_post(path: &str) -> Builder {
    request("POST", path)
        .header(ORIGIN, SERVER)
        .header(CSRF, "1")
}

async fn submit(router: &Router, builder: Builder, body: Value) -> Reply {
    send(
        router,
        builder
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
    )
    .await
}

async fn received(mailer: &FakeMailer, recovery_link: bool) -> Mail {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(mail) = mailer.last(EMAIL)
                && mail.link().is_some() == recovery_link
            {
                return mail;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("recovery fixture received mail")
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn browser_password_recovery_revokes_access_and_preserves_a_private_project(pool: DbPool) {
    migrate::prepare(&pool, true).await.expect("migrate");
    let setup = RandomTokens.issue().0;
    let encryption = RandomTokens.issue().0;
    let mail_secret = RandomTokens.issue().0;
    let mailer = Arc::new(FakeMailer::new());
    let email = EmailConfig::builder(format!("{SERVER}/auth/sign-in"), mail_secret.expose())
        .recovery(format!("{SERVER}/auth/recover"))
        .captcha(false)
        .build()
        .expect("email configuration");
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(
            AuthConfig::builder()
                .methods(vec![AuthMethod::Password, AuthMethod::Email])
                .public_url(SERVER)
                .email(email)
                .setup_token(setup.expose())
                .opaque_setup(generate_setup())
                .encryption(EncryptionConfig::new(encryption.expose()).expect("encryption key"))
                .build()
                .expect("auth configuration"),
        )
        .mailer(mailer.clone())
        .build()
        .await
        .expect("provider");
    let mut settings = config();
    settings.web_origin = Some(SERVER.parse().expect("origin"));
    let router = create_app(AppDependencies {
        stream_shutdown: Default::default(),
        config: settings,
        db: pool,
        auth,
        attachments: None,
    });

    let status = read(&router, "/web/api/auth/setup", None).await;
    assert_eq!(status.status, StatusCode::OK);
    assert_eq!(status.body["data"]["passwordRecovery"], true);
    assert_eq!(status.body["data"]["administratorPasswordEnrollment"], true);
    let minimum = u32::try_from(
        status.body["data"]["passwordMinLength"]
            .as_u64()
            .expect("password minimum"),
    )
    .expect("password minimum fits");

    register(&router, "gardener", Some(setup.expose())).await;
    let session = login(&router, "gardener", PASSWORD).await;
    let owner = session["data"]["user"]["id"].as_str().expect("owner ID");
    let token = data(&session, "token");
    let cookie = format!("__Host-milestones={token}");
    let email_change = "/web/api/auth/email/change";
    let wrong_owner = submit(
        &router,
        browser_post(email_change)
            .header(COOKIE, &cookie)
            .header("x-milestones-owner", uuid::Uuid::now_v7().to_string()),
        json!({"email":EMAIL}),
    )
    .await;
    assert_eq!(wrong_owner.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(wrong_owner.body["code"], "ACCOUNT_CHANGED");
    assert!(mailer.sent().is_empty());
    let own = |path| {
        browser_post(path)
            .header(COOKIE, &cookie)
            .header("x-milestones-owner", owner)
    };
    let (confirmation, first) = Login::start(PASSWORD).expect("start password confirmation");
    let started = submit(
        &router,
        browser_post("/web/api/auth/opaque/login/start"),
        json!({"username":"gardener","credentialRequest":base64url::encode(&first)}),
    )
    .await;
    assert_eq!(started.status, StatusCode::OK);
    let response = base64url::decode(data(&started.body, "credentialResponse"))
        .expect("OPAQUE confirmation response");
    let proof = confirmation
        .finish(PASSWORD, &response)
        .expect("password confirmation");
    let confirmed_password = submit(
        &router,
        own("/web/api/auth/opaque/confirm"),
        json!({
            "login":data(&started.body, "login"),
            "credentialFinalization":base64url::encode(&proof.finalization),
            "serverProof":bind_to_server(SERVER, &base64url::encode(&proof.session_key)).expect("trusted server"),
        }),
    )
    .await;
    assert_eq!(confirmed_password.status, StatusCode::NO_CONTENT);
    let change = submit(&router, own(email_change), json!({"email":EMAIL})).await;
    assert_eq!(change.status, StatusCode::ACCEPTED);
    let mail = received(&mailer, false).await;
    let code = code_for_server(SERVER, mail.code())
        .expect("trusted server")
        .expect("email code");
    let confirmed = submit(
        &router,
        own("/web/api/auth/email/confirm"),
        json!({"code":code}),
    )
    .await;
    assert_eq!(confirmed.status, StatusCode::OK);

    let session = login(&router, "gardener", PASSWORD).await;
    let old_token = data(&session, "token");
    let (device, _) = encrypted::start(&encrypted::line(&router, &session, false), &session).await;
    let key = Keys::generate(&mut OsRandom);
    let key_id = key.kid().to_string();
    let recovery = RecoveryKey::generate(&mut OsRandom);
    let slot_id = new_id(&mut OsRandom);
    let slot = key
        .recovery(&mut OsRandom, &slot_id, "Recovery key", &recovery)
        .expect("recovery slot");
    device
        .only_my_devices(key, vec![slot])
        .await
        .expect("private vault");
    let title = "A private plan kept through email recovery";
    let id = encrypted::create(&device, projects::COLLECTION, json!({"title":title})).await;
    drop(device);

    let no_csrf = submit(
        &router,
        request("POST", FORGOT).header(ORIGIN, SERVER),
        json!({"email":EMAIL}),
    )
    .await;
    assert_eq!(no_csrf.status, StatusCode::FORBIDDEN);
    let unknown = submit(
        &router,
        browser_post(FORGOT),
        json!({"email":"unknown@example.org"}),
    )
    .await;
    let eligible = submit(&router, browser_post(FORGOT), json!({"email":EMAIL})).await;
    assert_eq!(unknown.status, StatusCode::ACCEPTED);
    assert_eq!(eligible.status, StatusCode::ACCEPTED);
    assert_eq!(
        unknown.body["data"]["expiresInSecs"],
        eligible.body["data"]["expiresInSecs"]
    );
    assert_ne!(
        data(&unknown.body, "request"),
        data(&eligible.body, "request")
    );

    let mail = received(&mailer, true).await;
    assert!(
        mail.link()
            .expect("link")
            .starts_with(&format!("{SERVER}/auth/recover#"))
    );
    let proof = json!({"token":FakeMailer::token(&mail).expect("link fragment")});
    let wrong_origin = submit(
        &router,
        request("POST", RESET)
            .header(ORIGIN, "https://other.example.org")
            .header(CSRF, "1"),
        proof.clone(),
    )
    .await;
    assert_eq!(wrong_origin.status, StatusCode::FORBIDDEN);
    let reset = submit(&router, browser_post(RESET), proof.clone()).await;
    assert_eq!(reset.status, StatusCode::OK);
    assert!(!reset.headers.contains_key(SET_COOKIE));
    unauthorized(&read(&router, ME, Some(old_token)).await);
    unauthorized(&read(&router, "/api/v1/sealed/spaces", Some(old_token)).await);
    let replay_code = code_for_server(SERVER, mail.code())
        .expect("trusted server")
        .expect("recovery code");
    let replay = submit(
        &router,
        browser_post(RESET),
        json!({"email":EMAIL,"request":data(&eligible.body, "request"),"code":replay_code}),
    )
    .await;
    assert_eq!(replay.status, StatusCode::UNAUTHORIZED);
    assert_eq!(replay.body["code"], "INVALID_CODE");

    let new_password = "a different disposable recovery password";
    let (enrollment, first) = Registration::start(new_password, minimum).expect("OPAQUE start");
    let started = submit(
        &router,
        browser_post("/web/api/auth/opaque/enroll/start"),
        json!({
            "enrollment": data(&reset.body, "enrollment"),
            "registrationRequest": base64url::encode(&first),
        }),
    )
    .await;
    assert_eq!(started.status, StatusCode::OK);
    let response =
        base64url::decode(data(&started.body, "registrationResponse")).expect("OPAQUE response");
    let upload = enrollment
        .finish(new_password, &response)
        .expect("OPAQUE registration");
    let finish = submit(
        &router,
        browser_post("/web/api/auth/opaque/enroll/finish"),
        json!({
            "registration": data(&started.body, "registration"),
            "registrationRecord": base64url::encode(&upload.upload),
        }),
    )
    .await;
    assert_eq!(finish.status, StatusCode::OK);
    assert!(!finish.headers.contains_key(SET_COOKIE));

    let fresh = login(&router, "gardener", new_password).await;
    assert_eq!(fresh["data"]["user"]["id"], owner);
    let line = encrypted::line(&router, &fresh, false);
    let identity = encrypted::me(&fresh);
    let locked = Engine::connect(line.clone(), identity.clone(), None, None).await;
    assert_eq!(
        locked.err().map(|error| error.code()).as_deref(),
        Some("ENCRYPTION_LOCKED")
    );
    let fetched = read(&router, "/api/auth/vault", Some(data(&fresh, "token"))).await;
    assert_eq!(fetched.status, StatusCode::OK);
    let header: Header = serde_json::from_value(fetched.body["data"].clone()).expect("vault");
    assert_eq!(header.kid, key_id);
    let key = unlock(&header, &slot_id, &Secret::RecoveryKey(&recovery), None)
        .expect("unchanged recovery slot");
    let restored = Engine::open(line, identity, key, None)
        .await
        .expect("open private vault after fresh sign-in");
    let project = encrypted::ask(
        &restored,
        "GET",
        &format!("{}/{id}", projects::COLLECTION),
        "",
        Value::Null,
    )
    .await;
    assert_eq!(data(&project, "title"), title);
}
