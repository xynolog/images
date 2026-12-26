//! Pixels as a PNG, for an engine that takes an encoded image.
//!
//! No image library is used. The file is the least a PNG can be: its
//! signature, a header, the rows deflated as one stream, and the end mark. It
//! is the same bytes for the same pixels, every time.
//!
//! A PNG is a signature and then chunks. Each chunk is its data's length, a
//! name of four letters, the data, and a CRC-32 of the name and the data;
//! numbers are four bytes, the largest first. The header (`IHDR`) states the
//! width, the height, eight bits for each sample, the colour type 2 (red,
//! green, blue), and that nothing is interlaced. The pixels (`IDAT`) are a
//! zlib stream of the rows from the top, each row after one byte that names
//! its filter, which is 0 here: the row as it is.

use crate::pdf_reader::Pixels;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// How hard the rows are deflated: zlib's best.
const DEFLATE_LEVEL: u8 = 9;

/// The CRC-32 a PNG's chunks carry: ISO 3309's, the reflected polynomial
/// 0xEDB88320, begun and ended with every bit inverted.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// One chunk: its data's length, its name, the data, and the CRC-32 of the
/// name and the data.
fn chunk(into: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    let length = u32::try_from(data.len()).expect("a PNG chunk holds fewer than 2^32 bytes");
    into.extend_from_slice(&length.to_be_bytes());
    let named = into.len();
    into.extend_from_slice(name);
    into.extend_from_slice(data);
    let crc = crc32(&into[named..]);
    into.extend_from_slice(&crc.to_be_bytes());
}

/// `pixels` as a PNG of eight bits for each of red, green and blue.
pub fn png(pixels: &Pixels) -> Vec<u8> {
    let across = pixels.width() as usize * 3;
    let mut rows = Vec::with_capacity((across + 1) * pixels.height() as usize);
    for row in 0..pixels.height() as usize {
        rows.push(0);
        rows.extend_from_slice(&pixels.rgb()[row * across..(row + 1) * across]);
    }
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&pixels.width().to_be_bytes());
    header.extend_from_slice(&pixels.height().to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);

    let mut encoded = SIGNATURE.to_vec();
    chunk(&mut encoded, b"IHDR", &header);
    chunk(
        &mut encoded,
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&rows, DEFLATE_LEVEL),
    );
    chunk(&mut encoded, b"IEND", &[]);
    encoded
}

#[cfg(test)]
mod tests {
    //! A PNG made of pixels, read back by the rules of the format: its
    //! signature, its chunks and their CRCs, its header and its rows.

    use super::*;
    use miniz_oxide::inflate::decompress_to_vec_zlib;

    /// A number as a PNG writes one: four bytes, the largest first.
    fn number(four: &[u8]) -> u32 {
        u32::from_be_bytes(four.try_into().expect("a number is four bytes"))
    }

    /// The chunks of a PNG in their order, each as its name and its data.
    /// Each one's CRC is held to its name and its data.
    fn chunks(encoded: &[u8]) -> Vec<(&[u8], &[u8])> {
        assert_eq!(encoded[..8], SIGNATURE);
        let mut found = Vec::new();
        let mut at = 8;
        while at < encoded.len() {
            let length = number(&encoded[at..at + 4]) as usize;
            let (name, data) = (&encoded[at + 4..at + 8], &encoded[at + 8..at + 8 + length]);
            assert_eq!(
                number(&encoded[at + 8 + length..at + 12 + length]),
                crc32(&encoded[at + 4..at + 8 + length])
            );
            found.push((name, data));
            at += 12 + length;
        }
        found
    }

    fn rows(deflated: &[u8]) -> Vec<u8> {
        decompress_to_vec_zlib(deflated).expect("the rows are a zlib stream")
    }

    #[test]
    fn the_crc_is_iso_3309s_by_its_published_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        // The end mark every PNG closes with: no data, and the CRC of its name.
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    #[test]
    fn a_png_is_a_header_the_rows_deflated_and_an_end() {
        let pixels = Pixels::new(3, 2, (0..18).collect()).expect("three bytes for each pixel");
        let encoded = png(&pixels);
        let [(first, header), (second, deflated), (third, end)] = chunks(&encoded)[..] else {
            panic!("a PNG of three chunks");
        };
        assert_eq!(
            (first, second, third),
            (&b"IHDR"[..], &b"IDAT"[..], &b"IEND"[..])
        );
        // The width, the height, eight bits for a sample, the colour type of red, green and blue,
        // and nothing interlaced.
        assert_eq!(
            (number(&header[..4]), number(&header[4..8]), &header[8..]),
            (3, 2, &[8, 2, 0, 0, 0][..])
        );
        // Each row is its pixels, after a byte that says they are written as they are.
        let mut written: Vec<u8> = vec![0];
        written.extend(0..9);
        written.push(0);
        written.extend(9..18);
        assert_eq!(rows(deflated), written);
        assert!(end.is_empty());
    }

    #[test]
    fn an_image_of_one_pixel_is_one_row_of_three_bytes() {
        let pixels = Pixels::new(1, 1, vec![7, 8, 9]).expect("three bytes for each pixel");
        let encoded = png(&pixels);
        let [_, (_, deflated), _] = chunks(&encoded)[..] else {
            panic!("a PNG of three chunks");
        };
        assert_eq!(rows(deflated), [0, 7, 8, 9]);
    }

    #[test]
    fn pixels_that_are_not_three_bytes_for_each_pixel_are_refused() {
        // Refused as pixels, so that no PNG is ever made of them.
        for given in [0, 11, 13] {
            let refused =
                Pixels::new(2, 2, vec![0; given]).expect_err("not three bytes for each pixel");
            assert!(
                refused
                    .to_string()
                    .ends_with(&format!("is 12 bytes, and {given} were given")),
                "{refused}"
            );
        }
    }
}
