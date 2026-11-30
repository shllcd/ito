use bytes::Bytes;

use crate::error::RpcError;

pub const MEDIA_TYPE_TYX: &str = "application/tyx";

pub trait Message: tyx::Type + tyx::Encode + for<'de> tyx::Decode<'de> + Send + 'static {}

impl<T> Message for T where T: tyx::Type + tyx::Encode + for<'de> tyx::Decode<'de> + Send + 'static {}

pub fn encode<T: Message>(value: &T) -> Bytes {
    Bytes::from(tyx::to_vec(value))
}

pub fn decode<T: Message>(bytes: &[u8]) -> Result<T, RpcError> {
    tyx::from_slice(bytes).map_err(decode_error)
}

fn decode_error(error: tyx::Error) -> RpcError {
    RpcError::invalid_argument(format!("tyx decode: {error}"))
}
