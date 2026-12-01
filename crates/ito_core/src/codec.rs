use bytes::Bytes;

use crate::error::RpcError;

pub const MEDIA_TYPE_TYX: &str = "application/tyx";

pub fn encode<T: tyx::Encode + ?Sized>(value: &T) -> Bytes {
    Bytes::from(tyx::to_vec(value))
}

pub fn decode<'a, T: tyx::Decode<'a>>(bytes: &'a [u8]) -> Result<T, RpcError> {
    tyx::from_slice(bytes).map_err(decode_error)
}

fn decode_error(error: tyx::Error) -> RpcError {
    RpcError::invalid_argument(format!("tyx decode: {error}"))
}
