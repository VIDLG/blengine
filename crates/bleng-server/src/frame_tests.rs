//! Framing tests for the byte-stream carriers (they moved here with the codec).

use bytes::BytesMut;
use tokio_util::codec::{Decoder, Encoder};

use super::*;
use crate::protocol::{ServerFrame, to_json};

#[test]
fn the_byte_stream_codec_prefixes_one_json_object_with_its_length() {
    let frame = ServerFrame::ScanStarted {
        session: "7".to_owned(),
    };
    let mut buffer = BytesMut::new();
    ServerCodec::new()
        .encode(frame.clone(), &mut buffer)
        .unwrap();

    let payload = to_json(&frame);
    let (length, body) = buffer.split_at(4);
    assert_eq!(
        u32::from_be_bytes(length.try_into().unwrap()) as usize,
        payload.len()
    );
    assert_eq!(body, payload.as_bytes());

    // A client codec decodes exactly that framing, one frame at a time.
    let mut client = ClientCodec::new();
    let mut buffer = BytesMut::from(&buffer[..]);
    assert_eq!(
        client.decode(&mut buffer).unwrap(),
        Some(ServerFrame::ScanStarted {
            session: "7".to_owned()
        })
    );
    assert_eq!(
        client.decode(&mut buffer).unwrap(),
        None,
        "needs more bytes"
    );
}

#[test]
fn an_empty_byte_stream_frame_is_rejected() {
    let mut codec = ServerCodec::new();
    let mut buffer = BytesMut::from(&[0u8, 0, 0, 0][..]);
    assert!(matches!(
        codec.decode(&mut buffer),
        Err(FrameError::InvalidLength(0))
    ));
}
