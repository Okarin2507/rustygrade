use std::io;

use thiserror::Error;

pub(crate) mod reader;
pub(crate) mod writer;
mod zip64;

pub(crate) use reader::ZipReader;
pub(crate) use writer::ZipWriter;

pub(crate) const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
pub(crate) const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
pub(crate) const EOCD_SIG: u32 = 0x0605_4b50;
pub(crate) const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
pub(crate) const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
pub(crate) const ZIP64_EXTRA_TAG: u16 = 0x0001;

pub(crate) const FLAG_ENCRYPTED: u16 = 0x0001;
pub(crate) const FLAG_UTF8: u16 = 0x0800;

pub const METHOD_STORED: u16 = 0;
pub const METHOD_DEFLATED: u16 = 8;

#[derive(Debug, Error)]
pub enum ZipError {
    #[error("Invalid ZIP archive: {0}")]
    InvalidArchive(String),
    #[error("Unsafe path in ZIP archive: {0}")]
    PathTraversal(String),
    #[error("ZIP archive has too many entries (max {limit})")]
    TooManyEntries { limit: usize },
    #[error("ZIP entry '{name}' exceeds size limit ({limit} bytes)")]
    EntryTooLarge { name: String, limit: usize },
    #[error("ZIP archive exceeds total size limit ({limit} bytes)")]
    TotalTooLarge { limit: usize },
    #[error("ZIP archive looks like a zip bomb (entry '{name}')")]
    ZipBomb { name: String },
    #[error("ZIP entry '{name}' failed CRC-32 check")]
    CrcMismatch { name: String },
    #[error("ZIP entry '{name}' uses unsupported compression method {method}")]
    UnsupportedCompression { name: String, method: u16 },
    #[error("ZIP entry '{name}' is encrypted")]
    EncryptedEntry { name: String },
    #[error("I/O error reading or writing ZIP archive: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone)]
pub(crate) struct ZipEntryInfo {
    pub raw_name: String,
    pub method: u16,
    pub flags: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    pub is_dir: bool,
}
