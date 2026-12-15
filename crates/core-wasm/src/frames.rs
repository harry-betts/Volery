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
#[serde(tag = "t", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum JsResponse {
    Ok,
    Info { name: String, version: String, signup: String, has_accounts: bool },
    Backup { account: String, #[serde(with = "serde_bytes")] backup: Vec<u8> },
    Challenge { #[serde(with = "serde_bytes")] nonce: Vec<u8>, #[serde(with = "serde_bytes")] server_id: Vec<u8> },
    Sent { cursor: u64 },
    SyncDone { cursor: u64 },
    Roster { chain: Vec<serde_bytes::ByteBuf> },
    EnrolToken { token: String, expires_at: u64 },
    LinkOffer { endpoint: String, #[serde(with = "serde_bytes")] sig_pk: Vec<u8>, #[serde(with = "serde_bytes")] kem_pk: Vec<u8>, #[serde(with = "serde_bytes")] mac: Vec<u8> },
    LinkResult { account: Option<String>, wrapped_keyring: Option<serde_bytes::ByteBuf> },
    Presence { online: Vec<String> },
    Other,
}

#[derive(Serialize)]
#[serde(tag = "t", rename_all = "snake_case", rename_all_fields = "camelCase")]
enum JsPush {
    Deliver { cursor: u64, #[serde(with = "serde_bytes")] env: Vec<u8> },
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

/// Decodes a binary WebSocket message from the server.
#[wasm_bindgen(js_name = decodeServerFrame)]
pub fn decode_server_frame(bytes: &[u8]) -> Result<JsValue, JsError> {
    let f = ServerFrame::decode(bytes).map_err(|e| JsError::new(&e.to_string()))?;
    let out = match f {
        ServerFrame::Reply { rid, result: Err(e) } => JsFrame::Reply { rid, ok: None, error: Some(JsError_ { code: e.code, message: e.message }) },
        ServerFrame::Reply { rid, result: Ok(r) } => JsFrame::Reply {
            rid,
            error: None,
            ok: Some(match r {
                Response::Ok => JsResponse::Ok,
                Response::Info { name, version, signup, has_accounts } => JsResponse::Info { name, version, signup, has_accounts },
                Response::Backup { account, backup } => JsResponse::Backup { account: h(&account), backup },
                Response::Challenge { nonce, server_id } => JsResponse::Challenge { nonce, server_id: server_id.to_vec() },
                Response::Sent { cursor } => JsResponse::Sent { cursor },
                Response::SyncDone { cursor } => JsResponse::SyncDone { cursor },
                Response::Roster { chain } => JsResponse::Roster { chain: chain.iter().map(|s| serde_bytes::ByteBuf::from(cbor(s))).collect() },
                Response::EnrolToken { token, expires_at } => JsResponse::EnrolToken { token, expires_at },
                Response::LinkOffer { endpoint, sig_pk, kem_pk, mac } => JsResponse::LinkOffer { endpoint: h(&endpoint), sig_pk, kem_pk, mac },
                Response::LinkResult { account, wrapped_keyring } => {
                    JsResponse::LinkResult { account: account.as_ref().map(h), wrapped_keyring: wrapped_keyring.map(serde_bytes::ByteBuf::from) }
                }
                Response::Presence { online } => JsResponse::Presence { online: online.iter().map(h).collect() },
                Response::EnrolStatus { .. } => JsResponse::Other,
            }),
        },
        ServerFrame::Push { push } => JsFrame::Push {
            push: match push {
                Push::Deliver { cursor, env } => JsPush::Deliver { cursor, env: env.to_cbor() },
                Push::Roster { roster } => JsPush::Roster { roster: cbor(&roster) },
                Push::Presence { endpoint, online } => JsPush::Presence { endpoint: h(&endpoint), online },
                Push::EnrolPending { token, endpoint, sig_pk, kem_pk, mac, info_ct } => JsPush::EnrolPending { token, endpoint: h(&endpoint), sig_pk, kem_pk, mac, info_ct },
            },
        },
    };
    Ok(out.serialize(&serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true))?)
}
