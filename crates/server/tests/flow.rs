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
    tokio::spawn(async move {
        axum::serve(volery_server::gate::GatedListener(listener), volery_server::api(st).into_make_service_with_connect_info::<volery_server::gate::Peer>()).await.unwrap()
    });
    (format!("http://{addr}"), handle)
}

/// Text payloads don't shrink when compressed, like pasted images.
fn incompressible(len: usize) -> String {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (b'a' + (x % 26) as u8) as char
        })
        .collect()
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
    let open = Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hello".into(), origin: None, task: None, workspace: None, start: None, read_only: None, schedule: None };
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
        let rec = d_sess.seal(&device, &Payload::AgentMessage { parent: None, text: format!("part {i}") }).unwrap();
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
        Response::Sessions { sessions, .. } => {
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
    b.request(Request::UpdateBackup { backup_id: rotated.backup_id.clone(), backup: account::seal_backup(&rotated, &r3).unwrap(), replaces: None }).await.unwrap();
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
        Response::Sessions { sessions, .. } => assert!(sessions.is_empty()),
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

/// A signed-up, logged-in browser plus `devices` devices added to the roster
/// (and logged in). Returns everything a test needs.
struct Fixture {
    acct: volery_core::account::NewAccount,
    roster: volery_protocol::roster::Roster,
    signed: SignedRoster,
    client: Connection,
    client_rx: UnboundedReceiver<Push>,
    devices: Vec<(Identity, Connection, UnboundedReceiver<Push>)>,
}

async fn fixture(server: &str, devices: usize) -> Fixture {
    let acct = create_account("browser").unwrap();
    let (client, client_rx) = Connection::connect(server).await.unwrap();
    client.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None }).await.unwrap();
    client.authenticate(acct.keyring.account, &acct.identity).await.unwrap();
    let (mut roster, mut signed) = (acct.roster.clone(), acct.signed.clone());
    let ids: Vec<Identity> = (0..devices).map(|_| Identity::generate().unwrap()).collect();
    for (i, d) in ids.iter().enumerate() {
        let e = account::entry_for(&acct.keyring, Role::Device, d.id, d.sig_pk(), d.kem_pk_bytes(), &format!("device {i}")).unwrap();
        (roster, signed) = next_roster(acct.identity.id, &acct.identity.sig, &signed, &roster, |r| r.entries.push(e)).unwrap();
        client.request(Request::PublishRoster { roster: signed.clone() }).await.unwrap();
    }
    let mut devs = vec![];
    for d in ids {
        let (c, rx) = Connection::connect(server).await.unwrap();
        c.authenticate(acct.keyring.account, &d).await.unwrap();
        devs.push((d, c, rx));
    }
    Fixture { acct, roster, signed, client, client_rx, devices: devs }
}

/// Quotas count what is stored: replacing a slot costs only the difference, and
/// refused stores (duplicates, unknown sessions) cost nothing.
#[tokio::test]
async fn quota_counts_only_stored_bytes() {
    let server = start_server_with(Config { quota_bytes: 128 * 1024, ..Config::new("test", Signup::First) }).await;
    let f = fixture(&server, 1).await;
    let (dev, conn, _) = &f.devices[0];
    let account_id = f.acct.keyring.account;
    let wrap = targets(&f.roster, &[]).unwrap();
    // 40 × ~8 KB into one slot: 320 KB sent, ~8 KB stored.
    for i in 0..40 {
        let s = session::seal_slot(account_id, dev, Recipients::clients(), "status", &wrap, &Payload::Error { message: format!("{i}{}", "s".repeat(8 * 1024)) }).unwrap();
        conn.request(Request::Send { env: s }).await.unwrap_or_else(|e| panic!("slot update {i} refused: {e}"));
    }
    // Duplicates are refused and don't count either.
    let sid = volery_core::new_id().unwrap();
    let mut sess = Session::create(account_id, sid, Recipients::clients()).unwrap();
    f.client.request(Request::Send { env: sess.seal_open(&f.acct.identity, &Payload::Prompt { text: "x".into(), images: vec![] }, &wrap).unwrap() }).await.unwrap();
    let rec = sess.seal(&f.acct.identity, &Payload::Prompt { text: "y".repeat(5 * 1024), images: vec![] }).unwrap();
    f.client.request(Request::Send { env: rec.clone() }).await.unwrap();
    for _ in 0..10 {
        let e = f.client.request(Request::Send { env: rec.clone() }).await.unwrap_err();
        assert!(e.to_string().contains("duplicate"), "{e}");
    }
    let next = sess.seal(&f.acct.identity, &Payload::Prompt { text: "z".repeat(5 * 1024), images: vec![] }).unwrap();
    f.client.request(Request::Send { env: next }).await.expect("quota charged for refused duplicates");
}

/// Messages over the envelope limit get a clear error, and the connection stays up.
#[tokio::test]
async fn oversized_message_gets_an_error_reply() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let sid = volery_core::new_id().unwrap();
    let mut sess = Session::create(f.acct.keyring.account, sid, Recipients::clients()).unwrap();
    let wrap = targets(&f.roster, &[]).unwrap();
    f.client.request(Request::Send { env: sess.seal_open(&f.acct.identity, &Payload::Prompt { text: "x".into(), images: vec![] }, &wrap).unwrap() }).await.unwrap();
    let huge = Payload::Prompt { text: "y".repeat(volery_protocol::wire::MAX_ENVELOPE + 1024), images: vec![] };
    let e = f.client.request(Request::Send { env: sess.seal_live(&f.acct.identity, &huge).unwrap() }).await.unwrap_err();
    assert!(e.to_string().contains("too_large"), "{e}");
    assert!(f.client.request(Request::Presence).await.is_ok(), "connection dropped after an oversized message");
}

/// Before signing in a connection may only send so much, whatever the WebSocket layer would allow;
/// after signing in the same connection sends large messages freely.
#[tokio::test]
async fn strangers_cannot_make_the_server_buffer_big_messages() {
    let server = start_server().await;
    let (anon, _rx) = Connection::connect(&server).await.unwrap();
    let big = Request::UpdateBackup { backup_id: vec![0; 3 * 1024 * 1024], backup: vec![], replaces: None };
    assert!(anon.request(big).await.is_err(), "a 3 MB message before sign-in was accepted");
    assert!(anon.request(Request::Presence).await.is_err(), "the connection should have been cut");
    // Signed in, the same size goes through (and is answered, if only with a refusal).
    let f = fixture(&server, 0).await;
    let big = Request::UpdateBackup { backup_id: vec![0; 3 * 1024 * 1024], backup: vec![], replaces: None };
    let r = f.client.request(big).await;
    assert!(!matches!(&r, Err(e) if e.to_string().contains("closed") || e.to_string().contains("connection")), "{r:?}");
    assert!(f.client.request(Request::Presence).await.is_ok(), "signed-in connection was cut");
}

/// A connection is one endpoint: saying hello again after logging in is refused.
#[tokio::test]
async fn no_second_hello() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let e = f.client.request(Request::Hello { account: f.acct.keyring.account, endpoint: f.acct.identity.id }).await.unwrap_err();
    assert!(e.to_string().contains("conflict"), "{e}");
    assert!(f.client.request(Request::Presence).await.is_ok());
}

/// Devices write only to their own sessions and to sessions they opened.
#[tokio::test]
async fn devices_write_only_their_sessions() {
    let server = start_server().await;
    let f = fixture(&server, 2).await;
    let account_id = f.acct.keyring.account;
    let (a, a_conn, _) = &f.devices[0];
    let (b, b_conn, _) = &f.devices[1];
    // A browser opens a session on A; B can't write into it, A can.
    let sid = volery_core::new_id().unwrap();
    let mut sess = Session::create(account_id, sid, Recipients::endpoint_and_clients(a.id)).unwrap();
    let open = Payload::Prompt { text: "hi".into(), images: vec![] };
    f.client.request(Request::Send { env: sess.seal_open(&f.acct.identity, &open, &targets(&f.roster, &[a.id]).unwrap()).unwrap() }).await.unwrap();
    let mut forged = Session::create(account_id, sid, Recipients::clients()).unwrap();
    let e = b_conn.request(Request::Send { env: forged.seal(b, &Payload::Cancel).unwrap() }).await.unwrap_err();
    assert!(e.to_string().contains("forbidden"), "{e}");
    a_conn.request(Request::Send { env: sess.seal(a, &Payload::AgentMessage { parent: None, text: "ok".into() }).unwrap() }).await.unwrap();
    // B orchestrates a session on A: both may write.
    let sid2 = volery_core::new_id().unwrap();
    let mut child = Session::create(account_id, sid2, Recipients::endpoint_and_clients(a.id)).unwrap();
    b_conn.request(Request::Send { env: child.seal_open(b, &open, &targets(&f.roster, &[a.id]).unwrap()).unwrap() }).await.unwrap();
    b_conn.request(Request::Send { env: child.seal(b, &Payload::Cancel).unwrap() }).await.unwrap();
    a_conn.request(Request::Send { env: child.seal(a, &Payload::AgentMessage { parent: None, text: "done".into() }).unwrap() }).await.unwrap();
}

/// Sync streams a backlog larger than one batch, and its cursor is the last one sent.
#[tokio::test]
async fn sync_streams_a_large_backlog() {
    let server = start_server().await;
    let mut f = fixture(&server, 1).await;
    let (dev, conn, _) = &f.devices[0];
    let wrap = targets(&f.roster, &[]).unwrap();
    let mut last = 0;
    for i in 0..250 {
        let env = session::seal_direct(f.acct.keyring.account, dev, Recipients::clients(), Kind::Direct, &wrap, &Payload::Error { message: format!("{i}") }).unwrap();
        match conn.request(Request::Send { env }).await.unwrap() {
            Response::Sent { cursor } => last = cursor,
            r => panic!("{r:?}"),
        }
    }
    while f.client_rx.try_recv().is_ok() {}
    let (fresh, mut rx) = Connection::connect(&server).await.unwrap();
    fresh.authenticate(f.acct.keyring.account, &f.acct.identity).await.unwrap();
    match fresh.request(Request::Sync { after: 0 }).await.unwrap() {
        Response::SyncDone { cursor } => assert_eq!(cursor, last),
        r => panic!("{r:?}"),
    }
    let mut n = 0;
    while let Ok(p) = rx.try_recv() {
        if matches!(p, Push::Deliver { .. }) {
            n += 1;
        }
    }
    assert_eq!(n, 250, "every stored direct arrives before SyncDone");
}

/// Paging the session index never skips sessions, even ones updated in the same millisecond.
#[tokio::test]
async fn session_index_pages_without_gaps() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let wrap = targets(&f.roster, &[]).unwrap();
    let mut want = std::collections::HashSet::new();
    for _ in 0..6 {
        let sid = volery_core::new_id().unwrap();
        let mut s = Session::create(f.acct.keyring.account, sid, Recipients::clients()).unwrap();
        f.client.request(Request::Send { env: s.seal_open(&f.acct.identity, &Payload::Prompt { text: "x".into(), images: vec![] }, &wrap).unwrap() }).await.unwrap();
        want.insert(sid);
    }
    let (mut seen, mut before) = (std::collections::HashSet::new(), None);
    loop {
        let page = match f.client.request(Request::ListSessions { before, limit: 1 }).await.unwrap() {
            Response::Sessions { sessions, .. } => sessions,
            r => panic!("{r:?}"),
        };
        let Some(m) = page.last() else { break };
        before = Some(m.updated);
        seen.extend(page.iter().map(|m| m.session));
    }
    assert_eq!(seen, want);
}

/// Link offers must carry a real MAC; a link completes once, with the offered keys.
#[tokio::test]
async fn link_checks() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let (anon, _) = Connection::connect(&server).await.unwrap();
    let second = Identity::generate().unwrap();
    let code = LinkCode::generate().unwrap();
    let e = anon
        .request(Request::LinkOffer { link_id: code.link_id, endpoint: second.id, sig_pk: second.sig_pk(), kem_pk: second.kem_pk_bytes(), mac: vec![0; 1 << 20] })
        .await
        .unwrap_err();
    assert!(e.to_string().contains("invalid"), "{e}");
    // An offer for the endpoint with other keys than its roster entry can't be completed.
    let other = Identity::generate().unwrap();
    let decoy = LinkCode::generate().unwrap();
    let mac = decoy.mac(&second.id, &other.sig_pk(), &other.kem_pk_bytes()).unwrap();
    anon.request(Request::LinkOffer { link_id: decoy.link_id, endpoint: second.id, sig_pk: other.sig_pk(), kem_pk: other.kem_pk_bytes(), mac }).await.unwrap();
    let mac = code.mac(&second.id, &second.sig_pk(), &second.kem_pk_bytes()).unwrap();
    anon.request(Request::LinkOffer { link_id: code.link_id, endpoint: second.id, sig_pk: second.sig_pk(), kem_pk: second.kem_pk_bytes(), mac }).await.unwrap();
    let e = account::entry_for(&f.acct.keyring, Role::Client, second.id, second.sig_pk(), second.kem_pk_bytes(), "second").unwrap();
    let (_, s2) = next_roster(f.acct.identity.id, &f.acct.identity.sig, &f.signed, &f.roster, |r| r.entries.push(e)).unwrap();
    f.client.request(Request::PublishRoster { roster: s2 }).await.unwrap();
    let w = wrap_keyring_for(&f.acct.keyring, &decoy.link_id, &other.kem_pk_bytes()).unwrap();
    assert!(f.client.request(Request::LinkComplete { link_id: decoy.link_id, wrapped_keyring: w }).await.is_err(), "completed with mismatched keys");
    let w = wrap_keyring_for(&f.acct.keyring, &code.link_id, &second.kem_pk_bytes()).unwrap();
    f.client.request(Request::LinkComplete { link_id: code.link_id, wrapped_keyring: w.clone() }).await.unwrap();
    // A retry (its first reply lost) succeeds, and the first keyring stays.
    f.client.request(Request::LinkComplete { link_id: code.link_id, wrapped_keyring: vec![9; 32] }).await.unwrap();
    match anon.request(Request::LinkPoll { link_id: code.link_id }).await.unwrap() {
        Response::LinkResult { wrapped_keyring, account } => assert_eq!((wrapped_keyring, account), (Some(w), Some(f.acct.keyring.account))),
        r => panic!("{r:?}"),
    }
}

/// Anonymous link offers are limited per client network (behind a local
/// proxy, the address it forwarded), so nobody can use up the server's.
#[tokio::test]
async fn link_offers_are_limited_per_network() {
    let path = std::env::temp_dir().join(format!("volery-test-{}.db", volery_core::id_hex(&volery_core::new_id().unwrap())));
    let st = AppState::new(volery_server::db::Db::open(&path).unwrap(), Config::new("test", Signup::First)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = volery_server::api(st).into_make_service_with_connect_info::<volery_server::gate::Peer>();
    tokio::spawn(async move { axum::serve(volery_server::gate::GatedListener(listener), app).await.unwrap() });
    let server = format!("http://{addr}");
    let offer = |conn: Connection| async move {
        let who = Identity::generate().unwrap();
        let code = LinkCode::generate().unwrap();
        let mac = code.mac(&who.id, &who.sig_pk(), &who.kem_pk_bytes()).unwrap();
        conn.request(Request::LinkOffer { link_id: code.link_id, endpoint: who.id, sig_pk: who.sig_pk(), kem_pk: who.kem_pk_bytes(), mac }).await
    };
    let mut accepted = 0;
    let mut refused = None;
    // Several connections, so the per-connection request limit isn't what stops it.
    'outer: for _ in 0..4 {
        let (c, _) = Connection::connect(&server).await.unwrap();
        for _ in 0..12 {
            match offer(c.clone()).await {
                Ok(_) => accepted += 1,
                Err(e) => {
                    refused = Some(e.to_string());
                    break 'outer;
                }
            }
        }
    }
    let e = refused.expect("link offers never limited");
    assert!(e.contains("rate_limited") && e.contains("network"), "{e}");
    assert_eq!(accepted, volery_server::state::LINK_OFFERS_PER_SOURCE);
}

/// A device's inbox replay comes after its login reply and in cursor order,
/// even while new envelopes for it arrive: nothing newer overtakes the
/// backlog (a Record before its Open would be dropped), nothing comes twice.
#[tokio::test]
async fn inbox_replay_is_ordered_while_live_traffic_arrives() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let device = Identity::generate().unwrap();
    let e = account::entry_for(&f.acct.keyring, Role::Device, device.id, device.sig_pk(), device.kem_pk_bytes(), "offline").unwrap();
    let (roster, signed) = next_roster(f.acct.identity.id, &f.acct.identity.sig, &f.signed, &f.roster, |r| r.entries.push(e)).unwrap();
    f.client.request(Request::PublishRoster { roster: signed }).await.unwrap();

    // While the device is offline: an Open and enough records for several replay pages.
    let sid = volery_core::new_id().unwrap();
    let mut sess = Session::create(f.acct.keyring.account, sid, Recipients::endpoint_and_clients(device.id)).unwrap();
    let open = Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hi".into(), origin: None, task: None, workspace: None, start: None, read_only: None, schedule: None };
    f.client.request(Request::Send { env: sess.seal_open(&f.acct.identity, &open, &targets(&roster, &[device.id]).unwrap()).unwrap() }).await.unwrap();
    let big = Payload::Prompt { text: incompressible(60 * 1024), images: vec![] };
    const BACKLOG: usize = 80;
    const LIVE: usize = 40;
    for _ in 0..BACKLOG {
        f.client.request(Request::Send { env: sess.seal(&f.acct.identity, &big).unwrap() }).await.unwrap();
    }
    let live: Vec<_> = (0..LIVE).map(|i| sess.seal(&f.acct.identity, &Payload::Prompt { text: format!("live {i}"), images: vec![] }).unwrap()).collect();

    // The device logs in while the browser keeps sending.
    let client = f.client.clone();
    let sender = tokio::spawn(async move {
        for env in live {
            client.request(Request::Send { env }).await.unwrap();
        }
    });
    let (dev, mut rx) = Connection::connect(&server).await.unwrap();
    dev.authenticate(f.acct.keyring.account, &device).await.unwrap();
    let mut cursors = vec![];
    let mut kinds = vec![];
    while cursors.len() < 1 + BACKLOG + LIVE {
        let (cursor, env) = next_deliver(&mut rx).await;
        cursors.push(cursor);
        kinds.push(env.header.kind);
    }
    sender.await.unwrap();
    assert_eq!(kinds[0], Kind::Open, "the Open comes first");
    assert!(cursors.windows(2).all(|w| w[0] < w[1]), "out of order or repeated: {cursors:?}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rx.try_recv().is_err(), "something was delivered twice");
}

/// A page of the session index can be cut short by its size; `more` says
/// whether older sessions remain, and paging on finds them all.
#[tokio::test]
async fn session_index_says_when_more_remain() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let wrap = targets(&f.roster, &[]).unwrap();
    let mut want = std::collections::HashSet::new();
    for i in 0..6 {
        let sid = volery_core::new_id().unwrap();
        let mut s = Session::create(f.acct.keyring.account, sid, Recipients::clients()).unwrap();
        // Opening prompts with pasted images: a few of these fill a page.
        let text = if i % 2 == 0 { incompressible(500 * 1024) } else { "small".into() };
        f.client.request(Request::Send { env: s.seal_open(&f.acct.identity, &Payload::Prompt { text, images: vec![] }, &wrap).unwrap() }).await.unwrap();
        want.insert(sid);
    }
    let (mut seen, mut before, mut pages) = (std::collections::HashSet::new(), None, 0);
    loop {
        let (page, more) = match f.client.request(Request::ListSessions { before, limit: 50 }).await.unwrap() {
            Response::Sessions { sessions, more } => (sessions, more.expect("this server says")),
            r => panic!("{r:?}"),
        };
        pages += 1;
        seen.extend(page.iter().map(|m| m.session));
        if !more {
            break;
        }
        assert!(page.len() < 50, "a full page is only cut by size here");
        before = Some(page.last().unwrap().updated);
    }
    assert_eq!(seen, want);
    assert!(pages > 1, "the index fit one page; the test needs bigger opens");
    // Exactly `limit` sessions left: no phantom next page.
    match f.client.request(Request::ListSessions { before: None, limit: 6 }).await.unwrap() {
        Response::Sessions { sessions, more } => assert!(sessions.len() < 6 || more == Some(false)),
        r => panic!("{r:?}"),
    }
}

/// The recovery backup can't be pointed elsewhere, and only admins replace it.
#[tokio::test]
async fn backup_is_protected() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let e = f.client.request(Request::UpdateBackup { backup_id: vec![7; 32], backup: f.acct.backup.clone(), replaces: None }).await.unwrap_err();
    assert!(e.to_string().contains("invalid"), "{e}");
    f.client.request(Request::UpdateBackup { backup_id: f.acct.backup_id.clone(), backup: f.acct.backup.clone(), replaces: None }).await.unwrap();
    let teammate = Identity::generate().unwrap();
    let mut e = account::entry_for(&f.acct.keyring, Role::Client, teammate.id, teammate.sig_pk(), teammate.kem_pk_bytes(), "teammate").unwrap();
    e.admin = false;
    let (_, s2) = next_roster(f.acct.identity.id, &f.acct.identity.sig, &f.signed, &f.roster, |r| r.entries.push(e)).unwrap();
    f.client.request(Request::PublishRoster { roster: s2 }).await.unwrap();
    let (m, _) = Connection::connect(&server).await.unwrap();
    m.authenticate(f.acct.keyring.account, &teammate).await.unwrap();
    let e = m.request(Request::UpdateBackup { backup_id: f.acct.backup_id.clone(), backup: vec![1; 100], replaces: None }).await.unwrap_err();
    assert!(e.to_string().contains("forbidden"), "{e}");
}

/// Replacing the recovery key moves the backup to the new kit's id; the old kit finds nothing.
#[tokio::test]
async fn replaced_recovery_key_moves_the_backup() {
    let server = start_server().await;
    let f = fixture(&server, 0).await;
    let (r2, s2, kr, new_kit) = account::replace_recovery(&f.acct.recovery_kit, &f.acct.keyring, &f.signed, &f.roster).unwrap();
    // The server applies the same rule as everyone: this roster is accepted.
    f.client.request(Request::PublishRoster { roster: s2 }).await.unwrap();
    let backup = account::seal_backup(&kr, &r2).unwrap();
    // The id changes only for a request that names the old one.
    let e = f.client.request(Request::UpdateBackup { backup_id: kr.backup_id.clone(), backup: backup.clone(), replaces: None }).await.unwrap_err();
    assert!(e.to_string().contains("invalid"), "{e}");
    let e = f.client.request(Request::UpdateBackup { backup_id: kr.backup_id.clone(), backup: backup.clone(), replaces: Some(vec![9; 32]) }).await.unwrap_err();
    assert!(e.to_string().contains("invalid"), "{e}");
    f.client.request(Request::UpdateBackup { backup_id: kr.backup_id.clone(), backup: backup.clone(), replaces: Some(f.acct.backup_id.clone()) }).await.unwrap();
    // Sending it again (a retried handoff) is fine.
    f.client.request(Request::UpdateBackup { backup_id: kr.backup_id.clone(), backup: backup.clone(), replaces: Some(f.acct.backup_id.clone()) }).await.unwrap();
    let (anon, _) = Connection::connect(&server).await.unwrap();
    let got = match anon.request(Request::FetchBackup { backup_id: account::backup_id_from_kit(&new_kit).unwrap() }).await.unwrap() {
        volery_protocol::wire::Response::Backup { backup, .. } => backup,
        r => panic!("{r:?}"),
    };
    assert!(account::open_backup(&new_kit, &got).is_ok());
    assert!(anon.request(Request::FetchBackup { backup_id: f.acct.backup_id.clone() }).await.is_err());
}

/// Sign-up tokens: wrong guesses are limited server-wide, across connections.
#[tokio::test]
async fn signup_token_guesses_are_limited() {
    let server = start_server_with(Config::new("test", Signup::Token("correct horse".into()))).await;
    let mut limited = false;
    for _ in 0..30 {
        let (c, _) = Connection::connect(&server).await.unwrap();
        let a = create_account("guess").unwrap();
        let e = c.request(Request::CreateAccount { roster: a.signed, backup_id: a.backup_id, backup: a.backup, signup_token: Some("guess".into()) }).await.unwrap_err();
        if e.to_string().contains("rate_limited") {
            limited = true;
            break;
        }
    }
    assert!(limited, "token guesses never limited");
}

/// A raw HTTP/1.1 GET; returns the response head, lower-cased.
async fn http_head(addr: std::net::SocketAddr, path: &str, extra: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{extra}\r\n").as_bytes()).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out).to_ascii_lowercase();
    text.split("\r\n\r\n").next().unwrap().to_owned()
}

#[tokio::test]
async fn web_app_has_security_headers() {
    let ui = std::env::temp_dir().join(format!("volery-ui-{}", volery_core::id_hex(&volery_core::new_id().unwrap())));
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::write(ui.join("index.html"), "<!doctype html><title>Volery</title>").unwrap();
    std::fs::write(ui.join("theme-init.js"), "// theme").unwrap();
    let path = std::env::temp_dir().join(format!("volery-test-{}.db", volery_core::id_hex(&volery_core::new_id().unwrap())));
    let st = AppState::new(volery_server::db::Db::open(&path).unwrap(), Config::new("test", Signup::First)).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, volery_server::app(st, Some(ui), None)).await.unwrap() });

    let csp = format!("content-security-policy: {}", volery_server::CSP.to_ascii_lowercase());
    // The app, a static file, an unknown path (index.html), a missing download and the API.
    for p in ["/", "/theme-init.js", "/devices/abc", "/download/install.sh", "/healthz"] {
        let head = http_head(addr, p, "").await;
        assert!(head.contains(&csp), "{p}: {head}");
        assert!(head.contains("x-frame-options: deny"), "{p}");
        assert!(head.contains("x-content-type-options: nosniff"), "{p}");
        assert!(head.contains("referrer-policy: no-referrer"), "{p}");
        // Plain HTTP: no HSTS.
        assert!(!head.contains("strict-transport-security"), "{p}");
        assert_eq!(head.matches("content-security-policy:").count(), 1, "{p}");
    }
    assert!(http_head(addr, "/devices/abc", "").await.starts_with("http/1.1 200"));
    // The version, for the device installer (not the web app's index.html).
    let head = http_head(addr, "/v1/version", "").await;
    assert!(head.starts_with("http/1.1 200") && head.contains("text/plain"), "{head}");
    // Behind a TLS proxy: HSTS too.
    let head = http_head(addr, "/", "X-Forwarded-Proto: https\r\n").await;
    assert!(head.contains("strict-transport-security: max-age=31536000"), "{head}");
}

#[test]
fn csp_matches_the_caddyfile() {
    let caddy = include_str!("../../../deploy/Caddyfile");
    assert!(caddy.contains(&format!("Content-Security-Policy \"{}\"", volery_server::CSP)), "keep deploy/Caddyfile and volery_server::CSP the same");
}
