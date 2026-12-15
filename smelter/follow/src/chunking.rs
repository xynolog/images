//! Where a text is cut into the chunks that are embedded.

use std::fmt;

/// How a text is cut, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunking {
    chunk_size: u64,
    overlap: u64,
}

/// Why a chunking was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkingRefused;

impl fmt::Display for ChunkingRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for ChunkingRefused {}

impl Chunking {
    pub fn new(chunk_size: u64, overlap: u64) -> Result<Chunking, ChunkingRefused> {
        Ok(Chunking {
            chunk_size,
            overlap,
        })
    }
}

/// One piece of a text, and the offset the next cut starts at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    pub piece: String,
    pub next: usize,
}

/// An offset a text does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoOffset;

impl fmt::Display for NoOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no offset")
    }
}

impl std::error::Error for NoOffset {}

pub fn estimate_tokens(text: &str) -> usize {
    let _ = text;
    0
}

pub fn cut_chunk(text: &str, at: usize, chunking: &Chunking) -> Result<Cut, NoOffset> {
    let _ = (text, at, chunking);
    Ok(Cut {
        piece: String::new(),
        next: 0,
    })
}

pub fn chunk_text(text: &str, chunking: &Chunking) -> Vec<String> {
    let _ = (text, chunking);
    Vec::new()
}
