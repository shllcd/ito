use bytes::Bytes;

use crate::error::RpcError;

#[cfg(feature = "json")]
pub const MEDIA_TYPE: &str = "application/json";
#[cfg(not(feature = "json"))]
pub const MEDIA_TYPE: &str = "application/tyx";

#[cfg(feature = "json")]
pub fn encode<T: serde::Serialize + ?Sized>(value: &T) -> Result<Bytes, RpcError> {
    sonic_rs::to_vec(value).map(Bytes::from).map_err(|error| RpcError::internal(format!("json encode: {error}")))
}

#[cfg(not(feature = "json"))]
pub fn encode<T: tyx::Encode + ?Sized>(value: &T) -> Result<Bytes, RpcError> {
    Ok(Bytes::from(tyx::to_vec(value)))
}

#[cfg(feature = "json")]
pub fn decode<'a, T: serde::Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, RpcError> {
    sonic_rs::from_slice(bytes).map_err(decode_error)
}

#[cfg(not(feature = "json"))]
pub fn decode<'a, T: tyx::Decode<'a>>(bytes: &'a [u8]) -> Result<T, RpcError> {
    tyx::from_slice(bytes).map_err(decode_error)
}

#[cfg(feature = "json")]
fn decode_error(error: sonic_rs::Error) -> RpcError {
    RpcError::invalid_argument(format!("json decode: {error}"))
}

#[cfg(not(feature = "json"))]
fn decode_error(error: tyx::Error) -> RpcError {
    RpcError::invalid_argument(format!("tyx decode: {error}"))
}
