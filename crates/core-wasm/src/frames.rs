//! Server frames re-shaped for JavaScript: ids as hex, bytes as `Uint8Array`,
//! envelopes and rosters left as opaque CBOR for handing back to the core.

use serde::Serialize;
use volery_protocol::wire::{Push, Response, ServerFrame};
use wasm_bindgen::prelude::*;

#[derive(Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum JsFrame {
    Reply { rid: u32, ok: Option<JsResponse>, error: Option<JsError_> },
    Push { push: JsPush },
}

#[derive(Serialize)]
struct JsError_ {
    code: String,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsSessionMeta {
    session: String,
    device: Option<String>,
    created: u64,
    updated: u64,
    count: u64,
    #[serde(with = "serde_bytes")]
    open: Vec<u8>,
}

#[derive(Serialize)]
struct JsRecord {
    index: u64,
    #[serde(with = "serde_bytes")]
    env: Vec<u8>,
}

#[derive(Serialize)]
#[serde(tag = "t", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum JsResponse {
    Ok,
    Info { name: String, version: String, signup: String, has_accounts: bool, release_key: Option<String>, push_key: Option<String>, time: Option<f64> },
    Settings { retention_days: u32 },
    Backup { account: String, #[serde(with = "serde_bytes")] backup: Vec<u8> },
    Challenge { #[serde(with = "serde_bytes")] nonce: Vec<u8>, #[serde(with = "serde_bytes")] server_id: Vec<u8> },
    Sent { cursor: u64 },
    SyncDone { cursor: u64 },
    Roster { chain: Vec<serde_bytes::ByteBuf> },
    EnrolToken { token: String, expires_at: u64 },
    LinkOffer { endpoint: String, #[serde(with = "serde_bytes")] sig_pk: Vec<u8>, #[serde(with = "serde_bytes")] kem_pk: Vec<u8>, #[serde(with = "serde_bytes")] mac: Vec<u8> },
    LinkResult { account: Option<String>, wrapped_keyring: Option<serde_bytes::ByteBuf> },
    Presence { online: Vec<String> },
    Sessions { sessions: Vec<JsSessionMeta>, more: Option<bool> },
    Records { records: Vec<JsRecord>, keys: Vec<serde_bytes::ByteBuf>, count: u64 },
    Slots { slots: Vec<serde_bytes::ByteBuf> },
    Other,
}

#[derive(Serialize)]
#[serde(tag = "t", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum JsPush {
    Deliver { cursor: u64, index: Option<u64>, #[serde(with = "serde_bytes")] env: Vec<u8> },
    Roster { #[serde(with = "serde_bytes")] roster: Vec<u8> },
    Presence { endpoint: String, online: bool },
    EnrolPending {
        token: String,
        endpoint: String,
        #[serde(with = "serde_bytes")]
        sig_pk: Vec<u8>,
        #[serde(with = "serde_bytes")]
        kem_pk: Vec<u8>,
        #[serde(with = "serde_bytes")]
        mac: Vec<u8>,
        #[serde(with = "serde_bytes")]
        info_ct: Vec<u8>,
    },
}

fn cbor<T: Serialize>(v: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(v, &mut out).expect("in-memory");
    out
}

fn h(id: &[u8; 16]) -> String {
    hex::encode(id)
}

fn bytes(v: Vec<u8>) -> serde_bytes::ByteBuf {
    serde_bytes::ByteBuf::from(v)
}

/// Decodes a binary WebSocket message from the server.
#[wasm_bindgen(js_name = decodeServerFrame)]
pub fn decode_server_frame(data: &[u8]) -> Result<JsValue, JsError> {
    let f = ServerFrame::decode(data).map_err(|e| JsError::new(&e.to_string()))?;
    let out = match f {
        ServerFrame::Reply { rid, result: Err(e) } => JsFrame::Reply { rid, ok: None, error: Some(JsError_ { code: e.code, message: e.message }) },
        ServerFrame::Reply { rid, result: Ok(r) } => JsFrame::Reply {
            rid,
            error: None,
            ok: Some(match r {
                Response::Ok => JsResponse::Ok,
                Response::Info { name, version, signup, has_accounts, release_key, push_key, time } => JsResponse::Info { name, version, signup, has_accounts, release_key, push_key, time: time.map(|t| t as f64) },
                Response::Settings { retention_days } => JsResponse::Settings { retention_days },
                Response::Backup { account, backup } => JsResponse::Backup { account: h(&account), backup },
                Response::Challenge { nonce, server_id } => JsResponse::Challenge { nonce, server_id: server_id.to_vec() },
                Response::Sent { cursor } => JsResponse::Sent { cursor },
                Response::SyncDone { cursor } => JsResponse::SyncDone { cursor },
                Response::Roster { chain } => JsResponse::Roster { chain: chain.iter().map(|s| bytes(cbor(s))).collect() },
                Response::EnrolToken { token, expires_at } => JsResponse::EnrolToken { token, expires_at },
                Response::LinkOffer { endpoint, sig_pk, kem_pk, mac } => JsResponse::LinkOffer { endpoint: h(&endpoint), sig_pk, kem_pk, mac },
                Response::LinkResult { account, wrapped_keyring } => JsResponse::LinkResult { account: account.as_ref().map(h), wrapped_keyring: wrapped_keyring.map(bytes) },
                Response::Presence { online } => JsResponse::Presence { online: online.iter().map(h).collect() },
                Response::Sessions { sessions, more } => JsResponse::Sessions {
                    more,
                    sessions: sessions
                        .into_iter()
                        .map(|m| JsSessionMeta { session: h(&m.session), device: m.device.as_ref().map(h), created: m.created, updated: m.updated, count: m.count, open: m.open.to_cbor() })
                        .collect(),
                },
                Response::Records { records, keys, count } => JsResponse::Records {
                    records: records.into_iter().map(|(index, e)| JsRecord { index, env: e.to_cbor() }).collect(),
                    keys: keys.iter().map(|e| bytes(e.to_cbor())).collect(),
                    count,
                },
                Response::Slots { slots } => JsResponse::Slots { slots: slots.iter().map(|e| bytes(e.to_cbor())).collect() },
                Response::EnrolStatus { .. } => JsResponse::Other,
            }),
        },
        ServerFrame::Push { push } => JsFrame::Push {
            push: match push {
                Push::Deliver { cursor, index, env } => JsPush::Deliver { cursor, index, env: env.to_cbor() },
                Push::Roster { roster } => JsPush::Roster { roster: cbor(&roster) },
                Push::Presence { endpoint, online } => JsPush::Presence { endpoint: h(&endpoint), online },
                Push::EnrolPending { token, endpoint, sig_pk, kem_pk, mac, info_ct } => JsPush::EnrolPending { token, endpoint: h(&endpoint), sig_pk, kem_pk, mac, info_ct },
            },
        },
    };
    Ok(out.serialize(&serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true))?)
}
