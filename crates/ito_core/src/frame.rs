use bytes::Bytes;
use tyx::Type;
use uuid::Uuid;

use crate::cap::{CapId, Target};
use crate::cx::Meta;
use crate::error::RpcError;

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Request {
    pub target: Target,
    pub method: String,
    pub method_id: Option<u16>,
    pub meta: Meta,
    pub payload: Bytes,
}

#[derive(Debug, Clone)]
pub struct Response {
    pub meta: Meta,
    pub payload: Bytes,
    pub exported_cap: Option<CapId>,
}

#[derive(Debug, Type)]
struct RequestEnvelope {
    call_id: u64,
    request_id: Uuid,
    target: Target,
    method: String,
    method_id: Option<u16>,
    meta: Vec<(String, String)>,
    payload: Vec<u8>,
}

#[derive(Debug, Type)]
struct ResponseEnvelope {
    call_id: u64,
    meta: Vec<(String, String)>,
    exported_cap: Option<CapId>,
    outcome: ResponseOutcome,
}

#[derive(Debug, Type)]
enum ResponseOutcome {
    Ok(Vec<u8>),
    Err(RpcError),
}

pub fn encode_request(call_id: u64, request_id: Uuid, req: &Request) -> Vec<u8> {
    let meta = req.meta.iter().map(|(key, value)| (key.clone(), value.clone())).collect();
    let envelope = RequestEnvelope {
        call_id,
        request_id,
        target: req.target.clone(),
        method: req.method.clone(),
        method_id: req.method_id,
        meta,
        payload: req.payload.to_vec(),
    };
    tyx::to_vec(&envelope)
}

pub fn decode_request(bytes: &[u8]) -> Result<(u64, Uuid, Request), RpcError> {
    let envelope: RequestEnvelope = tyx::from_slice(bytes).map_err(bad_request_frame)?;
    let req = Request {
        target: envelope.target,
        method: envelope.method,
        method_id: envelope.method_id,
        meta: envelope.meta.into_iter().collect(),
        payload: Bytes::from(envelope.payload),
    };
    Ok((envelope.call_id, envelope.request_id, req))
}

pub fn encode_response(call_id: u64, result: Result<Response, RpcError>) -> Vec<u8> {
    let (meta, exported_cap, outcome) = match result {
        Ok(res) => (res.meta, res.exported_cap, ResponseOutcome::Ok(res.payload.to_vec())),
        Err(error) => (Meta::new(), None, ResponseOutcome::Err(error)),
    };
    let envelope = ResponseEnvelope { call_id, meta: meta.into_iter().collect(), exported_cap, outcome };
    tyx::to_vec(&envelope)
}

pub fn decode_response(bytes: &[u8]) -> Result<(u64, Result<Response, RpcError>), RpcError> {
    let envelope: ResponseEnvelope = tyx::from_slice(bytes).map_err(bad_response_frame)?;
    let outcome = match envelope.outcome {
        ResponseOutcome::Ok(payload) => {
            let meta = envelope.meta.into_iter().collect();
            let exported_cap = envelope.exported_cap;
            Ok(Response { meta, payload: Bytes::from(payload), exported_cap })
        }
        ResponseOutcome::Err(error) => Err(error),
    };
    Ok((envelope.call_id, outcome))
}

fn bad_request_frame(error: tyx::Error) -> RpcError {
    RpcError::protocol(format!("malformed request frame: {error}"))
}

fn bad_response_frame(error: tyx::Error) -> RpcError {
    RpcError::protocol(format!("malformed response frame: {error}"))
}
