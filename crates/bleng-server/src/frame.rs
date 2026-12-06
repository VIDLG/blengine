//! Length-prefixed JSON framing for the byte-stream carriers.
//!
//! A `u32` big-endian length in front of one UTF-8 JSON object. This lives with the carriers
//! rather than with the wire vocabulary: `bleng-wire` is data, and a front end that never
//! touches a byte stream (a Tauri `Channel`, a UniFFI record) should not pull a frame codec to
//! read the schema.
//!
//! The length prefix, buffering, partial reads and maximum size are `tokio-util`'s
//! [`LengthDelimitedCodec`]; this module only adds the JSON layer, so a carrier never
//! hand-rolls reframing. `tokio_serde`-style adapters would add `erased-serde` and a second
//! codec layer to save these two `impl`s, while taking away the two things that matter here: a
//! typed [`FrameError`] and one place that owns [`FrameSizeLimit`] (`MAX_REQUEST_FRAME_BYTES` /
//! `MAX_RESPONSE_FRAME_BYTES`).

use std::marker::PhantomData;

use bytes::{Bytes, BytesMut};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_util::codec::{Decoder, Encoder, LengthDelimitedCodec};

use crate::protocol::{
    ClientRequest, MAX_REQUEST_FRAME_BYTES, MAX_RESPONSE_FRAME_BYTES, ServerFrame,
};

/// Per-direction maximum frame size in bytes.
///
/// Requests are capped at [`MAX_REQUEST_FRAME_BYTES`] (64 KiB) while outbound server responses
/// allow up to [`MAX_RESPONSE_FRAME_BYTES`] (4 MiB) so large `Gatt` or `Devices` frames never
/// disconnect a client.
pub trait FrameSizeLimit {
    const MAX_BYTES: usize;
}

impl FrameSizeLimit for ClientRequest {
    const MAX_BYTES: usize = MAX_REQUEST_FRAME_BYTES;
}

impl FrameSizeLimit for ServerFrame {
    const MAX_BYTES: usize = MAX_RESPONSE_FRAME_BYTES;
}

/// A byte-stream frame that could not be read or decoded.
///
/// This lives here, not in `bleng-wire`: the JSON error is real, but the two other variants
/// are the length prefix's own failure modes, and the wire vocabulary crate owns no framing. A
/// front end that never touches a byte stream (a Tauri `Channel`, a UniFFI record) has no use for
/// this type.
///
/// Never fatal to the daemon: the carrier reports it as a protocol `Error` and closes that
/// session.
#[derive(Debug)]
pub enum FrameError {
    /// The stream itself failed before a whole frame was read.
    Io(std::io::Error),
    /// A length prefix that announced no payload at all.
    InvalidLength(usize),
    /// A payload that is not one protocol value.
    Json(serde_json::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::InvalidLength(length) => write!(formatter, "invalid frame length {length}"),
            Self::Json(error) => write!(formatter, "invalid frame payload: {error}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<std::io::Error> for FrameError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Length-prefixed JSON framing for byte-stream carriers: a `u32` big-endian
/// length in front of one UTF-8 JSON object.
///
/// The length prefix, buffering, partial reads and maximum size are
/// `tokio-util`'s [`LengthDelimitedCodec`]; this type only adds the JSON layer, so
/// a carrier never hand-rolls reframing.
///
/// Why not `tokio_serde` (or a similar adapter): it would add `erased-serde` and a second
/// codec layer to do what these two `impl`s do — `serde_json` over an already-correct frame
/// codec — while taking away the two things that matter here: a typed [`FrameError`] and one
/// place that owns [`FrameSizeLimit`] (`MAX_REQUEST_FRAME_BYTES` / `MAX_RESPONSE_FRAME_BYTES`).
/// The WebSocket carrier does not use this type at all;
/// `axum` owns its framing and the protocol's own text form owns the one message shape.
pub struct JsonCodec<In, Out> {
    decode_length: LengthDelimitedCodec,
    encode_length: LengthDelimitedCodec,
    _marker: PhantomData<fn() -> (In, Out)>,
}

impl<In, Out> JsonCodec<In, Out> {
    pub fn with_limits(max_decode: usize, max_encode: usize) -> Self {
        let mut decode_builder = LengthDelimitedCodec::builder();
        decode_builder.max_frame_length(max_decode);
        let mut encode_builder = LengthDelimitedCodec::builder();
        encode_builder.max_frame_length(max_encode);
        Self {
            decode_length: decode_builder.new_codec(),
            encode_length: encode_builder.new_codec(),
            _marker: PhantomData,
        }
    }
}

impl<In: FrameSizeLimit, Out: FrameSizeLimit> JsonCodec<In, Out> {
    pub fn new() -> Self {
        Self::with_limits(In::MAX_BYTES, Out::MAX_BYTES)
    }
}

impl<In: FrameSizeLimit, Out: FrameSizeLimit> Default for JsonCodec<In, Out> {
    fn default() -> Self {
        Self::new()
    }
}

impl<In, Out> Decoder for JsonCodec<In, Out>
where
    In: DeserializeOwned,
{
    type Item = In;
    type Error = FrameError;

    fn decode(&mut self, source: &mut BytesMut) -> Result<Option<In>, FrameError> {
        let Some(payload) = self.decode_length.decode(source)? else {
            return Ok(None);
        };
        if payload.is_empty() {
            return Err(FrameError::InvalidLength(0));
        }
        serde_json::from_slice(&payload)
            .map(Some)
            .map_err(FrameError::Json)
    }
}

impl<In, Out> Encoder<Out> for JsonCodec<In, Out>
where
    Out: Serialize,
{
    type Error = std::io::Error;

    fn encode(&mut self, value: Out, destination: &mut BytesMut) -> Result<(), std::io::Error> {
        let payload = serde_json::to_vec(&value).map_err(std::io::Error::other)?;
        self.encode_length.encode(Bytes::from(payload), destination)
    }
}

/// Server side of a byte-stream carrier: decode requests, encode frames.
pub type ServerCodec = JsonCodec<ClientRequest, ServerFrame>;
/// Client side of a byte-stream carrier: decode frames, encode requests. Used by
/// the one-shot CLI client and by tests.
pub type ClientCodec = JsonCodec<ServerFrame, ClientRequest>;

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
