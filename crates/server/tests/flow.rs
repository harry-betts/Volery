//! End-to-end protocol test against a real server: sign-up, device enrolment,
//! encrypted session traffic, offline delivery, history sync, forgery and
//! revocation. Uses the same crates the daemon and browser use.

use std::time::Duration;

use tokio::sync::mpsc::UnboundedReceiver;
use volery_core::{
    account::{self, create_account, next_roster},
    join::{self, DeviceHello, JoinCode},
    keys::Identity,
    session::{Received, Session, Unwrapper, targets},
};
use volery_net::Connection;
use volery_protocol::{
    Payload, Recipients,
    roster::{Role, SignedRoster},
    wire::{Push, Request, Response},
};
use volery_server::state::{AppState, Config, Signup};

async fn start_server() -> String {
    let _ = tracing_subscriber::fmt().with_env_filter("volery_server=debug").with_test_writer().try_init();
    let path = std::env::temp_dir().join(format!("volery-test-{}.db", volery_core::id_hex(&volery_core::new_id().unwrap())));
    let st = AppState::new(volery_server::db::Db::open(&path).unwrap(), Config { name: "test".into(), signup: Signup::First }).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, volery_server::api(st)).await.unwrap() });
    format!("http://{addr}")
}

async fn next_push(rx: &mut UnboundedReceiver<Push>) -> Push {
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("push within 5s").expect("connection open")
}

async fn next_deliver(rx: &mut UnboundedReceiver<Push>) -> (u64, volery_protocol::Envelope) {
    loop {
        if let Push::Deliver { cursor, env } = next_push(rx).await {
            return (cursor, env);
        }
    }
}

#[tokio::test]
async fn full_flow() {
    let server = start_server().await;

    // ---- sign-up -------------------------------------------------------
    let (anon, _) = Connection::connect(&server).await.unwrap();
    match anon.request(Request::Info).await.unwrap() {
        Response::Info { signup, has_accounts, .. } => assert_eq!((signup.as_str(), has_accounts), ("first", false)),
        r => panic!("{r:?}"),
    }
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

    // Recovery kit finds the backup.
    match anon.request(Request::FetchBackup { backup_id: account::backup_id_from_kit(&acct.recovery_kit).unwrap() }).await.unwrap() {
        Response::Backup { account, backup } => {
            assert_eq!(account, account_id);
            assert!(account::open_backup(&acct.recovery_kit, &backup).is_ok());
        }
        r => panic!("{r:?}"),
    }

    // ---- client logs in ------------------------------------------------
    let (client, mut client_rx) = Connection::connect(&server).await.unwrap();
    client.authenticate(account_id, &acct.identity).await.unwrap();
    // A stranger can't log in.
    let (bad, _) = Connection::connect(&server).await.unwrap();
    assert!(bad.authenticate(account_id, &Identity::generate().unwrap()).await.is_err());

    // ---- enrol a device ------------------------------------------------
    let token = match client.request(Request::CreateEnrolToken).await.unwrap() {
        Response::EnrolToken { token, .. } => token,
        r => panic!("{r:?}"),
    };
    let code = JoinCode::new(&server, &token, acct.keyring.ark_fingerprint()).unwrap();
    let code_on_device = JoinCode::decode(&code.encode()).unwrap();
    let device = Identity::generate().unwrap();
    let hello = DeviceHello { hostname: "tank".into(), os: "Debian".into() };
    let req = join::enrol_request(&code_on_device, &device, &hello).unwrap();
    let (dev_conn, mut dev_rx) = Connection::connect(&server).await.unwrap();
    dev_conn
        .request(Request::Enrol { token: token.clone(), endpoint: device.id, sig_pk: device.sig_pk(), kem_pk: device.kem_pk_bytes(), mac: req.mac, info_ct: req.info_ct })
        .await
        .unwrap();
    match dev_conn.request(Request::EnrolStatus { token: token.clone() }).await.unwrap() {
        Response::EnrolStatus { roster: None, .. } => {}
        r => panic!("approved too early: {r:?}"),
    }

    // Client sees the pending device, verifies it, approves via roster v2.
    let (ep, sig_pk, kem_pk) = match next_push(&mut client_rx).await {
        Push::EnrolPending { token: t, endpoint, sig_pk, kem_pk, mac, info_ct } => {
            assert_eq!(t, token);
            assert_eq!(join::verify_enrolment(&code, &endpoint, &sig_pk, &kem_pk, &mac, &info_ct).unwrap(), hello);
            (endpoint, sig_pk, kem_pk)
        }
        p => panic!("{p:?}"),
    };
    let entry = account::entry_for(&acct.keyring, Role::Device, ep, sig_pk, kem_pk, "NAS").unwrap();
    let (roster2, signed2) = next_roster(&acct.keyring, &acct.signed, &acct.roster, |r| r.entries.push(entry)).unwrap();
    client.request(Request::PublishRoster { roster: signed2.clone() }).await.unwrap();

    let chain = match dev_conn.request(Request::EnrolStatus { token: token.clone() }).await.unwrap() {
        Response::EnrolStatus { roster: Some(chain), account } => {
            assert_eq!(account, Some(account_id));
            chain
        }
        r => panic!("{r:?}"),
    };
    let dev_roster = SignedRoster::verify_chain(&chain, Some(&code_on_device.ark_fpr())).unwrap();
    assert_eq!(dev_roster, roster2);
    dev_conn.authenticate(account_id, &device).await.unwrap();

    // ---- encrypted session ---------------------------------------------
    let sid = volery_core::new_id().unwrap();
    let mut c_sess = Session::create(account_id, sid, Recipients::endpoint_and_clients(device.id)).unwrap();
    let open = Payload::SessionOpen { agent: "mock".into(), cwd: "".into(), title: None, prompt: "hello".into(), origin: None, task: None };
    let env = c_sess.seal_open(&acct.identity, &open, &targets(&roster2, &[device.id]).unwrap()).unwrap();
    client.request(Request::Send { env }).await.unwrap();

    let (cur, env) = next_deliver(&mut dev_rx).await;
    let dev_unwrap = Unwrapper::Endpoint(device.id, &device.kem);
    let (mut d_sess, p) = Session::join(&env, &dev_unwrap, &dev_roster, Recipients::clients()).unwrap();
    assert_eq!(p, open);
    dev_conn.request(Request::Ack { cursor: cur }).await.unwrap();

    let reply = Payload::TurnEnd { stop_reason: "end_turn".into() };
    dev_conn.request(Request::Send { env: d_sess.seal(&device, &reply).unwrap() }).await.unwrap();
    let (_, env) = next_deliver(&mut client_rx).await;
    let acct_unwrap = Unwrapper::Account(acct.keyring.all_akks().collect());
    assert_eq!(c_sess.receive(&env, &acct_unwrap, &roster2).unwrap(), Received::New(reply));

    // ---- offline delivery ----------------------------------------------
    drop(dev_conn);
    drop(dev_rx);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let later = Payload::Prompt { text: "while you were away".into() };
    client.request(Request::Send { env: c_sess.seal(&acct.identity, &later).unwrap() }).await.unwrap();
    let (dev_conn, mut dev_rx) = Connection::connect(&server).await.unwrap();
    dev_conn.authenticate(account_id, &device).await.unwrap();
    let (_, env) = next_deliver(&mut dev_rx).await;
    assert_eq!(d_sess.receive(&env, &dev_unwrap, &dev_roster).unwrap(), Received::New(later));

    // ---- history sync for a fresh client view ----------------------------
    let (c2, mut c2_rx) = Connection::connect(&server).await.unwrap();
    c2.authenticate(account_id, &acct.identity).await.unwrap();
    let done = c2.request(Request::Sync { after: 0 }).await.unwrap();
    let mut n = 0;
    while let Ok(Some(p)) = tokio::time::timeout(Duration::from_millis(300), c2_rx.recv()).await {
        if matches!(p, Push::Deliver { .. }) {
            n += 1;
        }
    }
    assert_eq!(n, 3, "open + reply + offline prompt");
    assert!(matches!(done, Response::SyncDone { .. }));

    // ---- forgery: device claims to be the client ------------------------
    let mut fake = c_sess.seal(&device, &Payload::Cancel).unwrap();
    fake.header.from = acct.identity.id;
    assert!(dev_conn.request(Request::Send { env: fake }).await.is_err());

    // ---- revocation kicks the device out --------------------------------
    let (_r3, signed3) = next_roster(&acct.keyring, &signed2, &roster2, |r| {
        r.entries.iter_mut().find(|e| e.id == device.id).unwrap().revoked = true;
    })
    .unwrap();
    client.request(Request::PublishRoster { roster: signed3 }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(dev_conn.request(Request::Presence).await.is_err(), "revoked device still connected");
    let (again, _) = Connection::connect(&server).await.unwrap();
    assert!(again.authenticate(account_id, &device).await.is_err());

    // Replaying an old roster version is refused.
    assert!(client.request(Request::PublishRoster { roster: signed2 }).await.is_err());
}

/// Linking a second browser, and recovering with the kit into a third.
#[tokio::test]
async fn link_and_recover() {
    use volery_core::account::{LinkCode, unwrap_keyring, wrap_keyring_for};
    let server = start_server().await;
    let acct = create_account("first browser").unwrap();
    let account_id = acct.keyring.account;
    let (a, _) = Connection::connect(&server).await.unwrap();
    a.request(Request::CreateAccount { roster: acct.signed.clone(), backup_id: acct.backup_id.clone(), backup: acct.backup.clone(), signup_token: None })
        .await
        .unwrap();
    a.authenticate(account_id, &acct.identity).await.unwrap();

    // ---- new browser offers itself ---------------------------------------
    let newbie = Identity::generate().unwrap();
    let code = LinkCode::generate().unwrap();
    let (n, _) = Connection::connect(&server).await.unwrap();
    let mac = code.mac(&newbie.id, &newbie.sig_pk(), &newbie.kem_pk_bytes()).unwrap();
    n.request(Request::LinkOffer { link_id: code.link_id, endpoint: newbie.id, sig_pk: newbie.sig_pk(), kem_pk: newbie.kem_pk_bytes(), mac }).await.unwrap();
    assert!(matches!(n.request(Request::LinkPoll { link_id: code.link_id }).await.unwrap(), Response::LinkResult { account: None, .. }));

    // Existing browser fetches, verifies, adds to roster, hands over the keyring.
    let typed = LinkCode::decode(&code.encode()).unwrap();
    let (ep, sig_pk, kem_pk, mac) = match a.request(Request::LinkGet { link_id: typed.link_id }).await.unwrap() {
        Response::LinkOffer { endpoint, sig_pk, kem_pk, mac } => (endpoint, sig_pk, kem_pk, mac),
        r => panic!("{r:?}"),
    };
    typed.verify(&ep, &sig_pk, &kem_pk, &mac).unwrap();
    // Completing before the roster includes the new client is refused.
    let w = wrap_keyring_for(&acct.keyring, &typed.link_id, &kem_pk).unwrap();
    let early = a.request(Request::LinkComplete { link_id: typed.link_id, wrapped_keyring: w.clone() }).await;
    assert!(matches!(&early, Err(volery_net::Error::Server(_))), "{early:?}");
    let e = account::entry_for(&acct.keyring, Role::Client, ep, sig_pk, kem_pk, "second browser").unwrap();
    let (r2, s2) = next_roster(&acct.keyring, &acct.signed, &acct.roster, |r| r.entries.push(e)).unwrap();
    a.request(Request::PublishRoster { roster: s2.clone() }).await.unwrap();
    a.request(Request::LinkComplete { link_id: typed.link_id, wrapped_keyring: w }).await.unwrap();

    let wrapped = match n.request(Request::LinkPoll { link_id: code.link_id }).await.unwrap() {
        Response::LinkResult { account: Some(acc), wrapped_keyring: Some(w) } => {
            assert_eq!(acc, account_id);
            w
        }
        r => panic!("{r:?}"),
    };
    let kr = unwrap_keyring(&newbie, &code.link_id, &wrapped).unwrap();
    assert_eq!(kr.ark_fingerprint(), acct.keyring.ark_fingerprint());
    let (n2, _) = Connection::connect(&server).await.unwrap();
    n2.authenticate(account_id, &newbie).await.unwrap();

    // ---- recovery with the kit into a third browser ------------------------
    let (anon, _) = Connection::connect(&server).await.unwrap();
    let backup = match anon.request(Request::FetchBackup { backup_id: account::backup_id_from_kit(&acct.recovery_kit).unwrap() }).await.unwrap() {
        Response::Backup { backup, .. } => backup,
        r => panic!("{r:?}"),
    };
    let kr = account::open_backup(&acct.recovery_kit, &backup).unwrap();
    let chain = match anon.request(Request::GetRosterFor { account: account_id }).await.unwrap() {
        Response::Roster { chain } => chain,
        r => panic!("{r:?}"),
    };
    let latest = SignedRoster::verify_chain(&chain, Some(&kr.ark_fingerprint())).unwrap();
    assert_eq!(latest, r2);
    let third = Identity::generate().unwrap();
    let e = account::entry_for(&kr, Role::Client, third.id, third.sig_pk(), third.kem_pk_bytes(), "recovered").unwrap();
    let (_r3, s3) = next_roster(&kr, chain.last().unwrap(), &latest, |r| r.entries.push(e)).unwrap();
    anon.request(Request::PublishRosterFor { account: account_id, roster: s3 }).await.unwrap();
    let (t, _) = Connection::connect(&server).await.unwrap();
    t.authenticate(account_id, &third).await.unwrap();

    // Someone without the keyring can't publish a roster for the account.
    let impostor = create_account("x").unwrap();
    let (_r, forged) = next_roster(&impostor.keyring, &impostor.signed, &impostor.roster, |_| {}).unwrap();
    assert!(anon.request(Request::PublishRosterFor { account: account_id, roster: forged }).await.is_err());
}
