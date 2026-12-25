//! A file's bytes as an answer: the whole, or the range that a read asks for, as
//! contract/TRANSPORT-HTTP.md § A range of a resource's bytes says.

use super::{error, log_unread};
use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::TryStreamExt;
use std::io::{Error, ErrorKind, SeekFrom};
use std::path::PathBuf;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use xynolog::service_texts::archivist_messages_http_content_range_not_satisfiable;

/// The answer to a read of the file at `path`, the content of `resource_id`,
/// that carries `headers`: the bytes the file has when it is opened, of which
/// only those sent are read. One that cannot be read to its end closes its
/// connection, and is logged.
pub async fn served(
    resource_id: &str,
    path: PathBuf,
    media_type: &str,
    headers: &HeaderMap,
) -> std::io::Result<Response> {
    let mut file = File::open(path).await?;
    let length = file.metadata().await?.len();
    let (status, count, content_range) = match answer(headers, length) {
        Answer::Whole => (StatusCode::OK, length, None),
        Answer::Part { from, to } => {
            file.seek(SeekFrom::Start(from)).await?;
            let range = format!("bytes {from}-{to}/{length}");
            (StatusCode::PARTIAL_CONTENT, to - from + 1, Some(range))
        }
        Answer::NotSatisfiable => {
            let mut refused = error(
                StatusCode::RANGE_NOT_SATISFIABLE,
                &archivist_messages_http_content_range_not_satisfiable(&length.to_string()),
            );
            set(
                &mut refused,
                header::CONTENT_RANGE,
                &format!("bytes */{length}"),
            )?;
            return Ok(refused);
        }
    };
    let of = resource_id.to_owned();
    let chunks = futures::stream::unfold(Some(file.take(count)), |left| async move {
        let mut left = left?;
        let mut chunk = vec![0u8; 64 * 1024];
        match left.read(&mut chunk).await {
            Ok(0) if left.limit() == 0 => None,
            Ok(0) => {
                let short = format!("the file ended {} bytes early", left.limit());
                Some((Err(Error::new(ErrorKind::UnexpectedEof, short)), None))
            }
            Ok(read) => {
                chunk.truncate(read);
                Some((Ok(Bytes::from(chunk)), Some(left)))
            }
            Err(error) => Some((Err(error), None)),
        }
    })
    .inspect_err(move |why| log_unread(&of, &why.to_string()));
    let mut response = (status, Body::from_stream(chunks)).into_response();
    set(&mut response, header::CONTENT_TYPE, media_type)?;
    set(&mut response, header::ACCEPT_RANGES, "bytes")?;
    set(&mut response, header::CONTENT_LENGTH, &count.to_string())?;
    if let Some(range) = content_range {
        set(&mut response, header::CONTENT_RANGE, &range)?;
    }
    Ok(response)
}

fn set(response: &mut Response, name: HeaderName, value: &str) -> std::io::Result<()> {
    let value = HeaderValue::from_str(value).map_err(Error::other)?;
    response.headers_mut().insert(name, value);
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Whole,
    /// The bytes from `from` to `to`, both sent.
    Part {
        from: u64,
        to: u64,
    },
    NotSatisfiable,
}

/// What a read that carries `headers` is answered with, of a file that holds
/// `length` bytes.
fn answer(headers: &HeaderMap, length: u64) -> Answer {
    let Some(end) = length.checked_sub(1) else {
        return Answer::Whole;
    };
    if headers.contains_key(header::IF_RANGE) {
        return Answer::Whole;
    }
    match range(headers) {
        None => Answer::Whole,
        Some(Range::Between { first, last }) if first <= end => Answer::Part {
            from: first,
            to: last.min(end),
        },
        Some(Range::Last(count)) if count > 0 => Answer::Part {
            from: length.saturating_sub(count),
            to: end,
        },
        Some(_) => Answer::NotSatisfiable,
    }
}

enum Range {
    Between { first: u64, last: u64 },
    Last(u64),
}

/// The one range `headers` ask for, unless they ask for none or in a way the
/// contract has a read ignore.
fn range(headers: &HeaderMap) -> Option<Range> {
    let mut stated = headers.get_all(header::RANGE).iter();
    let (Some(range), None) = (stated.next(), stated.next()) else {
        return None;
    };
    let (unit, range) = range.to_str().ok()?.split_once('=')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    match range.split_once('-')? {
        ("", count) => Some(Range::Last(number(count)?)),
        (first, "") => Some(Range::Between {
            first: number(first)?,
            last: u64::MAX,
        }),
        (first, last) => {
            let range = Range::Between {
                first: number(first)?,
                last: number(last)?,
            };
            (size(first) <= size(last)).then_some(range)
        }
    }
}

/// The number that `digits` write, or the largest there is for one past it,
/// which is past the end of any file.
fn number(digits: &str) -> Option<u64> {
    if digits.is_empty() {
        return None;
    }
    digits.bytes().try_fold(0u64, |number, digit| {
        digit.is_ascii_digit().then(|| {
            number
                .saturating_mul(10)
                .saturating_add(u64::from(digit - b'0'))
        })
    })
}

/// What orders numbers of any size by their digits.
fn size(digits: &str) -> (usize, &str) {
    let significant = digits.trim_start_matches('0');
    (significant.len(), significant)
}

#[cfg(test)]
mod tests;
