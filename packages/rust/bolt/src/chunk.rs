//! Bolt's framing. A message is sent as chunks, each led by its size in two
//! bytes, big-endian, of at most 65,535 bytes, and is ended by a chunk of
//! size zero. An empty chunk between messages is a NOOP.

use tokio::io::{AsyncRead, AsyncReadExt};

use crate::error::BoltError;

const MOST: usize = 0xFFFF;

/// `message`, chunked, onto `out`.
pub(crate) fn chunk(message: &[u8], out: &mut Vec<u8>) {
    for piece in message.chunks(MOST) {
        let size = u16::try_from(piece.len()).expect("a chunk holds at most 65,535 bytes");
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(piece);
    }
    out.extend_from_slice(&[0, 0]);
}

/// The next message from `reader`, its chunks joined, NOOPs before it passed over.
pub(crate) async fn message<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>, BoltError> {
    let mut message = Vec::new();
    loop {
        let size = usize::from(reader.read_u16().await?);
        if size == 0 {
            if message.is_empty() {
                continue;
            }
            return Ok(message);
        }
        let start = message.len();
        message.resize(start + size, 0);
        reader.read_exact(&mut message[start..]).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::{chunk, message};

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).expect("a byte in hex"))
            .collect()
    }

    // The examples of Neo4j's documentation, "Chunking".

    #[tokio::test]
    async fn one_chunk() {
        let sent = hex("00 10 00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 00 00");
        let payload = hex("00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F");
        assert_eq!(
            message(&mut sent.as_slice()).await.expect("a message"),
            payload
        );
        let mut chunked = Vec::new();
        chunk(&payload, &mut chunked);
        assert_eq!(chunked, sent);
    }

    #[tokio::test]
    async fn one_message_in_two_chunks() {
        let sent =
            hex("00 10 00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 00 04 01 02 03 04 00 00");
        assert_eq!(
            message(&mut sent.as_slice()).await.expect("a message"),
            hex("00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 01 02 03 04")
        );
    }

    #[tokio::test]
    async fn a_noop_between_two_messages_is_passed_over() {
        let sent = hex(
            "00 10 00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 00 00 00 00 00 08 0F 0E 0D 0C 0B 0A 09 08 00 00",
        );
        let mut reader = sent.as_slice();
        assert_eq!(
            message(&mut reader).await.expect("the first message"),
            hex("00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F")
        );
        assert_eq!(
            message(&mut reader).await.expect("the second message"),
            hex("0F 0E 0D 0C 0B 0A 09 08")
        );
        assert!(reader.is_empty());
    }

    #[tokio::test]
    async fn a_message_longer_than_a_chunk_is_split_where_a_chunk_is_full() {
        for length in [0xFFFE, 0xFFFF, 0x1_0000, 0x2_0001] {
            let payload: Vec<u8> = (0..length).map(|at| (at % 251) as u8).collect();
            let mut chunked = Vec::new();
            chunk(&payload, &mut chunked);
            let full = length / 0xFFFF;
            let rest = length % 0xFFFF;
            let pieces = full + usize::from(rest > 0);
            assert_eq!(chunked.len(), length + 2 * pieces + 2, "{length}");
            let first = u16::try_from(length.min(0xFFFF)).expect("a chunk's size");
            assert_eq!(chunked[..2], first.to_be_bytes(), "{length}");
            assert_eq!(&chunked[chunked.len() - 2..], &[0, 0]);
            assert_eq!(
                message(&mut chunked.as_slice()).await.expect("the message"),
                payload
            );
        }
    }
}
