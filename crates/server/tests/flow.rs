//! Protocol v2 against a real server: sign-up, enrolment, records vs live,
//! paging, slots, offline delivery, duplicates, forgery, revocation, linking,
//! recovery and key rotation. Uses the same crates the daemon and browser use.

use std::time::Duration;

use tokio::sync::mpsc::UnboundedReceiver;
use volery_core::{
    account::{self, LinkCode, create_account, next_roster, remove_client, unwrap_keyring, wrap_keyring_for},
    join::{self, DeviceHello, JoinCode},
    keys::Identity,
    session::{self, Received, Session, Unwrapper, targets},
};
use volery_net::Connection;
use volery_protocol::{
    Kind, Payload, Recipients,
    roster::{Role, SignedRoster},
    wire::{Push, Request, Response},
};
use volery_server::state::{AppState, Config, Signup};

async fn start_server() -> String {
    start_server_with(Config::new("test", Signup::First)).await
}

async fn start_server_with(config: Config) -> String {
    start_server_state(config).await.0
}

async fn start_server_state(config: Config) -> (String, volery_server::state::Shared) {
    let _ = tracing_subscriber::fmt().with_env_filter("volery_server=debug").with_test_writer().try_init();
    let path = std::env::temp_dir().join(format!("volery-test-{}.db", volery_core::id_hex(&volery_core::new_id().unwrap())));
    let st = AppState::new(volery_server::db::Db::open(&path).unwrap(), config).unwrap();
    let handle = st.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, volery_server::api(st)).await.unwrap() });
    (format!("http://{addr}"), handle)
}

async fn next_push(rx: &mut UnboundedReceiver<Push>) -> Push {
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("push within 5s").expect("connection open")
}

async fn next_deliver(rx: &mut UnboundedReceiver<Push>) -> (u64, volery_protocol::Envelope) {
    loop {
        if let Push::Deliver { cursor, env, .. } = next_push(rx).await {
            return (cursor, env);
        }
    }
}

#[tokio::test]
async fn full_flow() {
    let server = start_server().await;

    // ---- sign-up -------------------------------------------------------
    let (anon, _) = Connection::connect(&server).await.unwrap();
    let acct = create_account("test browser").unwrap();
    let account_id = acct.keyring.account;
    anon.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None })
        .await
        .unwrap();
    let second = create_account("intruder").unwrap();
    let e = anon
        .request(Request::CreateAccount { roster: second.signed, backup_id: second.backup_id, backup: second.backup, signup_token: None })
        .await
        .unwrap_err();
    assert!(e.to_string().contains("signup_closed"), "{e}");

    // ---- client logs in; device enrols -----------------------------------
    let (client, mut client_rx) = Connection::connect(&server).await.unwrap();
    client.authenticate(account_id, &acct.identity).await.unwrap();
    let token = match client.request(Request::CreateEnrolToken).await.unwrap() {
        Response::EnrolToken { token, .. } => token,
        r => panic!("{r:?}"),
    };
    let code = JoinCode::new(&server, &token, acct.signed.digest()).unwrap();
    let on_device = JoinCode::decode(&code.encode()).unwrap();
    let device = Identity::generate().unwrap();
    let hello = DeviceHello { hostname: "tank".into(), os: "Debian".into() };
    let req = join::enrol_request(&on_device, &device, &hello).unwrap();
    let (dev_conn, mut dev_rx) = Connection::connect(&server).await.unwrap();
    dev_conn
        .request(Request::Enrol { token: token.clone(), endpoint: device.id, sig_pk: device.sig_pk(), kem_pk: device.kem_pk_bytes(), mac: req.mac, info_ct: req.info_ct })
        .await
        .unwrap();
    let (ep, sig_pk, kem_pk) = match next_push(&mut client_rx).await {
        Push::EnrolPending { endpoint, sig_pk, kem_pk, mac, info_ct, .. } => {
            assert_eq!(join::verify_enrolment(&code, &endpoint, &sig_pk, &kem_pk, &mac, &info_ct).unwrap(), hello);
            (endpoint, sig_pk, kem_pk)
        }
        p => panic!("{p:?}"),
    };
    let entry = account::entry_for(&acct.keyring, Role::Device, ep, sig_pk, kem_pk, "NAS").unwrap();
    let (roster2, signed2) = next_roster(acct.identity.id, &acct.identity.sig, &acct.signed, &acct.roster, |r| r.entries.push(entry)).unwrap();
    client.request(Request::PublishRoster { roster: signed2.clone() }).await.unwrap();
    let chain = match dev_conn.request(Request::EnrolStatus { token }).await.unwrap() {
        Response::EnrolStatus { roster: Some(chain), .. } => chain,
        r => panic!("{r:?}"),
    };
    let dev_roster = SignedRoster::verify_chain(&chain, Some(&on_device.account_fpr())).unwrap();
    assert_eq!(dev_roster, roster2);
    dev_conn.authenticate(account_id, &device).await.unwrap();

    // ---- open, records, live ----------------------------------------------
    let sid = volery_core::new_id().unwrap();
    let mut c_sess = Session::create(account_id, sid, Recipients::endpoint_and_clients(device.id)).unwrap();
    let open = Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hello".into(), origin: None, task: None, workspace: None, start: None };
    let env = c_sess.seal_open(&acct.identity, &open, &targets(&roster2, &[device.id]).unwrap()).unwrap();
    assert!(matches!(client.request(Request::Send { env: env.clone() }).await.unwrap(), Response::Sent { cursor: 0 }));
    assert!(client.request(Request::Send { env }).await.is_err(), "replayed envelope accepted");

    let (cur, env) = next_deliver(&mut dev_rx).await;
    let dev_unwrap = Unwrapper::Endpoint(device.id, &device.kem);
    let (mut d_sess, p) = Session::join(&env, &dev_unwrap, &dev_roster, Recipients::clients()).unwrap();
    assert_eq!(p, open);
    dev_conn.request(Request::Ack { cursor: cur }).await.unwrap();

    let live = d_sess.seal_live(&device, &Payload::AgentUpdate { updates: vec![serde_json::json!({"sessionUpdate": "agent_message_chunk"})] }).unwrap();
    assert!(matches!(dev_conn.request(Request::Send { env: live }).await.unwrap(), Response::Sent { cursor: 0 }));
    for i in 0..5 {
        let rec = d_sess.seal(&device, &Payload::AgentMessage { text: format!("part {i}") }).unwrap();
        match dev_conn.request(Request::Send { env: rec }).await.unwrap() {
            Response::Sent { cursor } => assert_eq!(cursor, i + 1, "server assigns the next index"),
            r => panic!("{r:?}"),
        }
    }
    let acct_unwrap = Unwrapper::Account(acct.keyring.all_akks().collect());
    let (_, env) = next_deliver(&mut client_rx).await;
    assert_eq!(env.header.kind, Kind::Live);
    assert!(matches!(c_sess.receive(&env, &acct_unwrap, &roster2).unwrap(), Received::New(Payload::AgentUpdate { .. })));

    // ---- index + paging: a fresh browser view ------------------------------
    match client.request(Request::ListSessions { before: None, limit: 10 }).await.unwrap() {
        Response::Sessions { sessions } => {
            assert_eq!(sessions.len(), 1);
            assert_eq!((sessions[0].session, sessions[0].device, sessions[0].count), (sid, Some(device.id), 6), "live events aren't stored");
        }
        r => panic!("{r:?}"),
    }
    let (page, keys, count) = match client.request(Request::GetRecords { session: sid, before: None, limit: 3 }).await.unwrap() {
        Response::Records { records, keys, count } => (records, keys, count),
        r => panic!("{r:?}"),
    };
    assert_eq!((count, page.iter().map(|(i, _)| *i).collect::<Vec<_>>()), (6, vec![3, 4, 5]));
    let mut view = Session::empty(account_id, sid, Recipients::endpoint_and_clients(device.id));
    view.learn_keys(&keys, &acct_unwrap, &roster2);
    for (_, e) in &page {
        assert!(matches!(view.receive(e, &acct_unwrap, &roster2).unwrap(), Received::New(Payload::AgentMessage { .. })));
    }
    match client.request(Request::GetRecords { session: sid, before: Some(3), limit: 10 }).await.unwrap() {
        Response::Records { records, .. } => assert_eq!(records.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![0, 1, 2]),
        r => panic!("{r:?}"),
    }

    // ---- slots: latest only --------------------------------------------------
    for n in 0..3 {
        let s = session::seal_slot(account_id, &device, Recipients::clients(), "status", &targets(&dev_roster, &[]).unwrap(), &Payload::Error { message: format!("v{n}") }).unwrap();
        dev_conn.request(Request::Send { env: s }).await.unwrap();
    }
    match client.request(Request::GetSlots).await.unwrap() {
        Response::Slots { slots } => {
            assert_eq!(slots.len(), 1);
            assert_eq!(session::open_direct(&slots[0], &acct_unwrap, &roster2).unwrap().1, Payload::Error { message: "v2".into() });
        }
        r => panic!("{r:?}"),
    }

    // ---- offline delivery of a record ------------------------------------------
    drop(dev_conn);
    drop(dev_rx);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let later = Payload::Prompt { text: "while you were away".into(), images: vec![] };
    client.request(Request::Send { env: c_sess.seal(&acct.identity, &later).unwrap() }).await.unwrap();
    let (dev_conn, mut dev_rx) = Connection::connect(&server).await.unwrap();
    dev_conn.authenticate(account_id, &device).await.unwrap();
    let (_, env) = next_deliver(&mut dev_rx).await;
    assert_eq!(d_sess.receive(&env, &dev_unwrap, &dev_roster).unwrap(), Received::New(later));

    // ---- forgery; devices can't list the account's sessions ------------------------
    let mut fake = c_sess.seal(&device, &Payload::Cancel).unwrap();
    fake.header.from = acct.identity.id;
    assert!(dev_conn.request(Request::Send { env: fake }).await.is_err());
    assert!(dev_conn.request(Request::ListSessions { before: None, limit: 5 }).await.is_err());

    // ---- revocation kicks the device out --------------------------------------------
    let (_r3, signed3) = next_roster(acct.identity.id, &acct.identity.sig, &signed2, &roster2, |r| {
        r.entries.iter_mut().find(|e| e.id == device.id).unwrap().revoked = true;
    })
    .unwrap();
    client.request(Request::PublishRoster { roster: signed3 }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(dev_conn.request(Request::Presence).await.is_err(), "revoked device still connected");
    assert!(client.request(Request::PublishRoster { roster: signed2 }).await.is_err(), "old roster replayed");
}

/// Linking a second browser, recovering into a third, and rotating keys on removal.
#[tokio::test]
async fn link_recover_and_rotate() {
    let server = start_server().await;
    let acct = create_account("first browser").unwrap();
    let account_id = acct.keyring.account;
    let (a, _) = Connection::connect(&server).await.unwrap();
    a.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None })
        .await
        .unwrap();
    a.authenticate(account_id, &acct.identity).await.unwrap();

    // ---- link a second browser --------------------------------------------------
    let second = Identity::generate().unwrap();
    let code = LinkCode::generate().unwrap();
    let (n, _) = Connection::connect(&server).await.unwrap();
    let mac = code.mac(&second.id, &second.sig_pk(), &second.kem_pk_bytes()).unwrap();
    n.request(Request::LinkOffer { link_id: code.link_id, endpoint: second.id, sig_pk: second.sig_pk(), kem_pk: second.kem_pk_bytes(), mac }).await.unwrap();
    let (ep, sig_pk, kem_pk, mac) = match a.request(Request::LinkGet { link_id: code.link_id }).await.unwrap() {
        Response::LinkOffer { endpoint, sig_pk, kem_pk, mac } => (endpoint, sig_pk, kem_pk, mac),
        r => panic!("{r:?}"),
    };
    code.verify(&ep, &sig_pk, &kem_pk, &mac).unwrap();
    let e = account::entry_for(&acct.keyring, Role::Client, ep, sig_pk, kem_pk.clone(), "second browser").unwrap();
    let (r2, s2) = next_roster(acct.identity.id, &acct.identity.sig, &acct.signed, &acct.roster, |r| r.entries.push(e)).unwrap();
    a.request(Request::PublishRoster { roster: s2.clone() }).await.unwrap();
    let w = wrap_keyring_for(&acct.keyring, &code.link_id, &kem_pk).unwrap();
    a.request(Request::LinkComplete { link_id: code.link_id, wrapped_keyring: w }).await.unwrap();
    let wrapped = match n.request(Request::LinkPoll { link_id: code.link_id }).await.unwrap() {
        Response::LinkResult { wrapped_keyring: Some(w), .. } => w,
        r => panic!("{r:?}"),
    };
    let k2 = unwrap_keyring(&second, &code.link_id, &wrapped).unwrap();
    let (b, _) = Connection::connect(&server).await.unwrap();
    b.authenticate(account_id, &second).await.unwrap();

    // ---- the second browser removes the first; keys rotate -------------------------
    let (r3, s3, rotated) = remove_client(&second, &k2, &s2, &r2, &acct.identity.id).unwrap();
    b.request(Request::PublishRoster { roster: s3.clone() }).await.unwrap();
    b.request(Request::UpdateBackup { backup_id: rotated.backup_id.clone(), backup: account::seal_backup(&rotated, &r3).unwrap() }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(a.request(Request::Presence).await.is_err(), "removed browser still connected");
    // The removed browser can't sign rosters any more, even unauthenticated.
    let mut stale = r3.clone();
    stale.version += 1;
    stale.prev = s3.digest();
    let forged = stale.sign(acct.identity.id, &acct.identity.sig).unwrap();
    let (anon, _) = Connection::connect(&server).await.unwrap();
    assert!(anon.request(Request::PublishRosterFor { account: account_id, roster: forged }).await.is_err());

    // ---- recovery with the kit into a third browser ---------------------------------
    let backup = match anon.request(Request::FetchBackup { backup_id: account::backup_id_from_kit(&acct.recovery_kit).unwrap() }).await.unwrap() {
        Response::Backup { backup, .. } => backup,
        r => panic!("{r:?}"),
    };
    let account::Recovered { keyring: kr, id: rec_id, sig: rec_key, .. } = account::open_backup(&acct.recovery_kit, &backup).unwrap();
    assert_eq!(kr.akk_pk.as_bytes(), rotated.akk_pk.as_bytes(), "backup has the rotated keys");
    let chain = match anon.request(Request::GetRosterFor { account: account_id }).await.unwrap() {
        Response::Roster { chain } => chain,
        r => panic!("{r:?}"),
    };
    let latest = SignedRoster::verify_chain(&chain, Some(&acct.signed.digest())).unwrap();
    let third = Identity::generate().unwrap();
    let e = account::entry_for(&kr, Role::Client, third.id, third.sig_pk(), third.kem_pk_bytes(), "recovered").unwrap();
    let (_r4, s4) = next_roster(rec_id, &rec_key, chain.last().unwrap(), &latest, |r| r.entries.push(e)).unwrap();
    anon.request(Request::PublishRosterFor { account: account_id, roster: s4 }).await.unwrap();
    let (t, _) = Connection::connect(&server).await.unwrap();
    t.authenticate(account_id, &third).await.unwrap();
}

/// Abuse limits: anonymous request floods and per-account storage quotas.
#[tokio::test]
async fn rate_limits_and_quota() {
    let server = start_server_with(Config { quota_bytes: 64 * 1024, ..Config::new("test", Signup::First) }).await;

    let (anon, _) = Connection::connect(&server).await.unwrap();
    let mut limited = 0;
    for _ in 0..40 {
        if let Err(e) = anon.request(Request::Info).await {
            assert!(e.to_string().contains("rate_limited"), "{e}");
            limited += 1;
        }
    }
    assert!(limited > 0, "an anonymous flood was never limited");

    let acct = create_account("quota browser").unwrap();
    let (c, _) = Connection::connect(&server).await.unwrap();
    c.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None }).await.unwrap();
    c.authenticate(acct.keyring.account, &acct.identity).await.unwrap();
    let sid = volery_core::new_id().unwrap();
    let mut sess = Session::create(acct.keyring.account, sid, Recipients::clients()).unwrap();
    let open = Payload::Prompt { text: "x".into(), images: vec![] };
    c.request(Request::Send { env: sess.seal_open(&acct.identity, &open, &targets(&acct.roster, &[]).unwrap()).unwrap() }).await.unwrap();
    let big = Payload::Prompt { text: "y".repeat(20 * 1024), images: vec![] };
    let mut refused = None;
    for i in 0..10 {
        if let Err(e) = c.request(Request::Send { env: sess.seal(&acct.identity, &big).unwrap() }).await {
            refused = Some((i, e.to_string()));
            break;
        }
    }
    let (i, e) = refused.expect("quota never enforced");
    assert!(e.contains("quota") && i <= 3, "{i}: {e}");
    // Live traffic isn't stored, so it doesn't count.
    c.request(Request::Send { env: sess.seal_live(&acct.identity, &big).unwrap() }).await.unwrap();
}

/// Retention: admins set it; sessions idle longer than that are swept.
#[tokio::test]
async fn retention() {
    let (server, st) = start_server_state(Config::new("test", Signup::First)).await;
    let acct = create_account("browser").unwrap();
    let (c, _) = Connection::connect(&server).await.unwrap();
    c.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None }).await.unwrap();
    c.authenticate(acct.keyring.account, &acct.identity).await.unwrap();
    let sid = volery_core::new_id().unwrap();
    let mut sess = Session::create(acct.keyring.account, sid, Recipients::clients()).unwrap();
    c.request(Request::Send { env: sess.seal_open(&acct.identity, &Payload::Prompt { text: "x".into(), images: vec![] }, &targets(&acct.roster, &[]).unwrap()).unwrap() }).await.unwrap();

    assert!(matches!(c.request(Request::GetSettings).await.unwrap(), Response::Settings { retention_days: 0 }));
    let later = volery_core::now_ms() + 2 * 86_400_000;
    assert_eq!(st.sweep_retention_at(later), 0, "keep forever by default");
    c.request(Request::SetRetention { days: 1 }).await.unwrap();
    assert!(matches!(c.request(Request::GetSettings).await.unwrap(), Response::Settings { retention_days: 1 }));
    assert_eq!(st.sweep_retention_at(volery_core::now_ms()), 0, "fresh sessions stay");
    assert_eq!(st.sweep_retention_at(later), 1);
    match c.request(Request::ListSessions { before: None, limit: 10 }).await.unwrap() {
        Response::Sessions { sessions } => assert!(sessions.is_empty()),
        r => panic!("{r:?}"),
    }
}

/// Teams: a member browser works with the account but can't change it.
#[tokio::test]
async fn members_cannot_change_the_account() {
    let server = start_server().await;
    let acct = create_account("owner").unwrap();
    let (a, _) = Connection::connect(&server).await.unwrap();
    a.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None }).await.unwrap();
    a.authenticate(acct.keyring.account, &acct.identity).await.unwrap();
    let teammate = Identity::generate().unwrap();
    let mut e = account::entry_for(&acct.keyring, Role::Client, teammate.id, teammate.sig_pk(), teammate.kem_pk_bytes(), "teammate").unwrap();
    e.admin = false;
    let (r2, s2) = next_roster(acct.identity.id, &acct.identity.sig, &acct.signed, &acct.roster, |r| r.entries.push(e)).unwrap();
    a.request(Request::PublishRoster { roster: s2.clone() }).await.unwrap();

    let (m, _) = Connection::connect(&server).await.unwrap();
    m.authenticate(acct.keyring.account, &teammate).await.unwrap();
    // The member can't sign the next roster (e.g. to remove the owner)…
    assert!(next_roster(teammate.id, &teammate.sig, &s2, &r2, |r| r.entries[0].revoked = true).is_err());
    let mut forged = r2.clone();
    forged.version += 1;
    forged.prev = s2.digest();
    forged.entries[0].revoked = true;
    let signed = forged.sign(teammate.id, &teammate.sig).unwrap();
    assert!(m.request(Request::PublishRoster { roster: signed }).await.is_err());
    // …or delete history or change retention.
    assert!(m.request(Request::SetRetention { days: 1 }).await.is_err());
    assert!(m.request(Request::DeleteSession { session: volery_core::new_id().unwrap() }).await.is_err());
    // But it is part of the account.
    assert!(m.request(Request::GetSettings).await.is_ok());
}
