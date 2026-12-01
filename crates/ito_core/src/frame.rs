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

#[derive(Debug, Clone)]
pub struct Frame {
    pub head: Bytes,
    pub payload: Bytes,
}

impl Frame {
    #[must_use]
    pub fn len(&self) -> usize {
        self.head.len() + self.payload.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.head.is_empty() && self.payload.is_empty()
    }
}

#[derive(Debug, Type)]
struct RequestEnvelope {
    call_id: u64,
    request_id: Uuid,
    target: Target,
    method: String,
    method_id: Option<u16>,
    meta: Vec<(String, String)>,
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
    Ok,
    Err(RpcError),
}

pub fn encode_request(call_id: u64, request_id: Uuid, req: &Request) -> Frame {
    let envelope = RequestEnvelope {
        call_id,
        request_id,
        target: req.target.clone(),
        method: req.method.clone(),
        method_id: req.method_id,
        meta: req.meta.iter().map(|(key, value)| (key.clone(), value.clone())).collect(),
    };
    Frame { head: head_with_payload_length(&envelope, req.payload.len()), payload: req.payload.clone() }
}

pub fn decode_request(frame: &Bytes) -> Result<(u64, Uuid, Request), RpcError> {
    let mut reader = tyx::Reader::new(frame);
    let envelope: RequestEnvelope = tyx::Decode::decode(&mut reader).map_err(bad_request_frame)?;
    let payload = reader.len_prefixed().map_err(bad_request_frame)?;
    if !reader.is_empty() {
        return Err(bad_request_frame(tyx::Error::TrailingBytes));
    }
    let req = Request {
        target: envelope.target,
        method: envelope.method,
        method_id: envelope.method_id,
        meta: envelope.meta.into_iter().collect(),
        payload: frame.slice_ref(payload),
    };
    Ok((envelope.call_id, envelope.request_id, req))
}

pub fn encode_response(call_id: u64, result: Result<Response, RpcError>) -> Frame {
    match result {
        Ok(res) => {
            let envelope = ResponseEnvelope {
                call_id,
                meta: res.meta.into_iter().collect(),
                exported_cap: res.exported_cap,
                outcome: ResponseOutcome::Ok,
            };
            let head = head_with_payload_length(&envelope, res.payload.len());
            Frame { head, payload: res.payload }
        }
        Err(error) => {
            let envelope = ResponseEnvelope { call_id, meta: Vec::new(), exported_cap: None, outcome: ResponseOutcome::Err(error) };
            Frame { head: head_with_payload_length(&envelope, 0), payload: Bytes::new() }
        }
    }
}

pub fn decode_response(frame: &Bytes) -> Result<(u64, Result<Response, RpcError>), RpcError> {
    let mut reader = tyx::Reader::new(frame);
    let envelope: ResponseEnvelope = tyx::Decode::decode(&mut reader).map_err(bad_response_frame)?;
    let call_id = envelope.call_id;
    let outcome = match envelope.outcome {
        ResponseOutcome::Ok => {
            let payload = reader.len_prefixed().map_err(bad_response_frame)?;
            if !reader.is_empty() {
                return Err(bad_response_frame(tyx::Error::TrailingBytes));
            }
            Ok(Response {
                meta: envelope.meta.into_iter().collect(),
                payload: frame.slice_ref(payload),
                exported_cap: envelope.exported_cap,
            })
        }
        ResponseOutcome::Err(error) => Err(error),
    };
    Ok((call_id, outcome))
}

fn head_with_payload_length<T: tyx::Encode>(envelope: &T, payload_len: usize) -> Bytes {
    let mut writer = tyx::Writer::from(tyx::to_vec(envelope));
    writer.varint(payload_len as u64);
    Bytes::from(writer.into_vec())
}

fn bad_request_frame(error: tyx::Error) -> RpcError {
    RpcError::protocol(format!("malformed request frame: {error}"))
}

fn bad_response_frame(error: tyx::Error) -> RpcError {
    RpcError::protocol(format!("malformed response frame: {error}"))
}
