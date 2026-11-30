//! Length-prefixed JSON framing for the byte-stream carriers.
//!
//! A `u32` big-endian length in front of one UTF-8 JSON object. This lives with the carriers
//! rather than with the wire vocabulary: `bleng-protocol` is data, and a front end that never
//! touches a byte stream (a Tauri `Channel`, a UniFFI record) should not pull a frame codec to
//! read the schema.
//!
//! The length prefix, buffering, partial reads and maximum size are `tokio-util`'s
//! [`LengthDelimitedCodec`]; this module only adds the JSON layer, so a carrier never
//! hand-rolls reframing. `tokio_serde`-style adapters would add `erased-serde` and a second
//! codec layer to save these two `impl`s, while taking away the two things that matter here: a
//! typed [`FrameError`] and one place that owns [`MAX_FRAME_BYTES`].

use std::marker::PhantomData;

use bytes::{Bytes, BytesMut};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio_util::codec::{Decoder, Encoder, LengthDelimitedCodec};

use crate::protocol::{ClientRequest, MAX_FRAME_BYTES, ServerFrame};

/// A byte-stream frame that could not be read or decoded.
///
/// This lives here, not in `bleng-protocol`: the JSON error is real, but the two other variants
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
/// place that owns [`MAX_FRAME_BYTES`]. The WebSocket carrier does not use this type at all;
/// `axum` owns its framing and the protocol's own text form owns the one message shape.
pub struct JsonCodec<In, Out> {
    length: LengthDelimitedCodec,
    _marker: PhantomData<fn() -> (In, Out)>,
}

impl<In, Out> JsonCodec<In, Out> {
    pub fn new() -> Self {
        let mut builder = LengthDelimitedCodec::builder();
        builder.max_frame_length(MAX_FRAME_BYTES);
        Self {
            length: builder.new_codec(),
            _marker: PhantomData,
        }
    }
}

impl<In, Out> Default for JsonCodec<In, Out> {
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
        let Some(payload) = self.length.decode(source)? else {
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
        self.length.encode(Bytes::from(payload), destination)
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
