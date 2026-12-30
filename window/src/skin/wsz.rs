//! Streaming, allocation-bounded Winamp `.wsz` (ZIP) skin parsing.
//!
//! The parser deliberately treats the archive as untrusted input.  Directory
//! validation is completed before any entry is unpacked, and all variable
//! length reads use checked offsets and slices. It only ever reads from memory.
//!
//! By Amery Martinat, changed here to look only at the sheets the player wears, and to unpack run-length sheets.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};

use super::policy::{
    BmpInfo, MAX_BMP_DIM, MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_TEXT_BYTES, MAX_UNPACKED_TOTAL, SkinPolicyError, ZipEntryMeta,
    validate_bmp_header, validate_wsz_directory,
};
use flate2::read::DeflateDecoder;
use thiserror::Error;

/// The sheets the player draws, and the two texts with its colours.
const WORN: [&str; 14] = ["main.bmp", "titlebar.bmp", "cbuttons.bmp", "text.bmp", "numbers.bmp", "nums_ex.bmp", "playpaus.bmp", "monoster.bmp", "volume.bmp", "balance.bmp", "posbar.bmp", "shufrep.bmp", "pledit.txt", "viscolor.txt"];
const MAX_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;
const MAX_DECODED_RGBA_BYTES: usize = 64 * 1024 * 1024;
const EOCD_MIN_LEN: usize = 22;
const CENTRAL_HEADER_LEN: usize = 46;
const LOCAL_HEADER_LEN: usize = 30;
const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const ZIP64_EXTRA_ID: u16 = 0x0001;
const CRC32_POLYNOMIAL: u32 = 0xEDB8_8320;
const BMP_MAGIC: &[u8] = b"BM";

/// Errors produced while parsing or decoding an untrusted skin archive.
#[derive(Debug, Error)]
pub enum WszError {
    /// The shared skin policy rejected an archive or one of its contents.
    #[error("skin policy violation: {0}")]
    Policy(#[from] SkinPolicyError),
    /// The ZIP structure is malformed or inconsistent.
    #[error("malformed ZIP archive: {0}")]
    MalformedZip(&'static str),
    /// ZIP64 structures are intentionally outside the supported format.
    #[error("ZIP64 archives are not supported")]
    Zip64Unsupported,
    /// The BMP structure is malformed or uses an unsupported layout.
    #[error("malformed BMP: {0}")]
    MalformedBmp(&'static str),
    /// The entry uses a compression method other than Store or Deflate.
    #[error("unsupported compression method {0}")]
    UnsupportedCompression(u16),
    /// The entry has the ZIP encryption flag set.
    #[error("encrypted ZIP entry: {0}")]
    EncryptedEntry(String),
    /// The unpacked bytes do not have the CRC-32 recorded in the ZIP metadata.
    #[error("CRC-32 mismatch for {0}")]
    CrcMismatch(String),
    /// An entry exceeded its declared size or one of the global unpack limits.
    #[error("inflate limit exceeded for {0}")]
    InflateLimitExceeded(String),
    /// An underlying streaming decoder reported an I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// A validated BMP and its top-down, row-major RGBA8888 pixels.
#[derive(Debug, Clone)]
pub struct DecodedBmp {
    /// The shared, validated BMP metadata.
    pub info: BmpInfo,
    /// Exactly `width * height * 4` bytes in RGBA order.
    pub rgba: Vec<u8>,
}

/// The recognized contents of a validated `.wsz` archive.
#[derive(Debug, Clone)]
pub struct ParsedWszSkin {
    /// Decoded bitmaps keyed by lowercase canonical relative path.
    pub bitmaps: BTreeMap<String, DecodedBmp>,
    /// Validated UTF-8 text sheets keyed by lowercase canonical relative path.
    pub text_sheets: BTreeMap<String, String>,
    /// Total bytes unpacked from all non-directory entries.
    #[cfg_attr(not(test), allow(dead_code))]
    pub total_unpacked: u64,
}

struct ParsedZipEntry {
    meta: ZipEntryMeta,
    raw_name: String,
    flags: u16,
    method: u16,
    crc32: u32,
    directory: bool,
}

/// Parse and validate an in-memory `.wsz` archive without performing file or
/// network I/O.
///
/// # Errors
///
/// Returns an error for an oversized or malformed archive, a policy violation,
/// an unsupported or encrypted entry, a limit violation, a CRC mismatch, or a
/// decoder failure.
pub fn parse_wsz_bytes(archive: &[u8]) -> Result<ParsedWszSkin, WszError> {
    if archive.len() > MAX_ARCHIVE_BYTES {
        return Err(WszError::MalformedZip(
            "archive exceeds the 16 MiB input cap",
        ));
    }

    let (central_offset, central_size, entry_count) = central_directory(archive)?;
    let entries = parse_central_directory(archive, central_offset, central_size, entry_count)?;

    // This call must remain before the unpacking loop.  In particular, path
    // policy, compression-ratio caps, and non-overlapping local record bounds
    // are checked before a malicious entry can consume decoder resources.
    let metas: Vec<ZipEntryMeta> = entries.iter().map(|entry| entry.meta.clone()).collect();
    validate_wsz_directory(&metas)?;

    let mut bitmaps = BTreeMap::new();
    let mut text_sheets = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut total_unpacked = 0_u64;
    let mut total_decoded_rgba = 0_usize;

    for entry in &entries {
        let key = canonical_key(&entry.meta.name)?;
        if !seen.insert(key.clone()) {
            return Err(WszError::MalformedZip("duplicate canonical entry path"));
        }

        // Only what the player wears is unpacked at all. Cursors, readmes and the rest are never looked at.
        let base = key.rsplit('/').next().unwrap_or("").to_owned();
        if entry.directory || !WORN.contains(&base.as_str()) || bitmaps.contains_key(&base) || text_sheets.contains_key(&base) {
            continue;
        }
        let bytes = unpack_entry(archive, entry, central_offset, &mut total_unpacked)?;
        if ieee_crc32(&bytes) != entry.crc32 {
            return Err(WszError::CrcMismatch(entry.raw_name.clone()));
        }

        // A sheet that breaks a rule is left out, and the player shows nothing there. Real skins often have one that's odd.
        if extension(&base) == "bmp" {
            // Validation is intentionally a separate, preceding step: the
            // decoder must never be called on an unvalidated header.
            let bytes = plain_bmp(&bytes).unwrap_or(bytes);
            if let Ok(info) = validate_bmp_header(&bytes) {
                let rgba_len = usize::try_from(info.width)
                    .ok()
                    .and_then(|w| usize::try_from(info.height).ok().and_then(|h| w.checked_mul(h)))
                    .and_then(|px| px.checked_mul(4));
                let Some(next_total) = rgba_len.and_then(|n| total_decoded_rgba.checked_add(n)) else {
                    return Err(WszError::MalformedBmp("decoded RGBA pixel budget overflow"));
                };
                if next_total > MAX_DECODED_RGBA_BYTES {
                    return Err(WszError::MalformedBmp("skin exceeds 64 MiB decoded pixel budget"));
                }
                if let Ok(rgba) = decode_bmp(&bytes) {
                    total_decoded_rgba = next_total;
                    bitmaps.insert(base, DecodedBmp { info, rgba });
                }
            }
        } else if bytes.len() <= MAX_TEXT_BYTES {
            // Old skins aren't UTF-8. Every byte is a character here, and only numbers and colours are read from it.
            text_sheets.insert(base, bytes.iter().map(|&b| char::from(b)).collect());
        }
    }

    Ok(ParsedWszSkin {
        bitmaps,
        text_sheets,
        total_unpacked,
    })
}

/// Winamp's own skin has run-length packed sheets (`BI_RLE8`). This writes such a sheet out as a plain one, which then goes through
/// the same checks as every other. The room for it is set by the checked size, and nothing the runs say can reach outside it.
fn plain_bmp(bytes: &[u8]) -> Option<Vec<u8>> {
    if slice_at(bytes, 0, 2)? != BMP_MAGIC || u16_le_at(bytes, 28)? != 8 || u32_le_at(bytes, 30)? != 1 {
        return None;
    }
    let (w, h) = (usize::try_from(i32_le_at(bytes, 18)?).ok()?, usize::try_from(i32_le_at(bytes, 22)?).ok()?);
    let (start, most) = (usize::try_from(u32_le_at(bytes, 10)?).ok()?, MAX_BMP_DIM as usize);
    if w == 0 || h == 0 || w > most || h > most || !(54..=4096).contains(&start) {
        return None;
    }
    let (stride, mut out) = (w.next_multiple_of(4), bytes.get(..start)?.to_vec());
    let size = stride * h;
    out.resize(start + size, 0);
    let (mut packed, mut x, mut y) = (bytes.get(start..)?.iter().copied(), 0_usize, 0_usize);
    let mut set = |x: usize, y: usize, v: u8| {
        if x < w && y < h {
            if let Some(p) = out.get_mut(start + y * stride + x) {
                *p = v;
            }
        }
    };
    // Every turn takes at least two bytes, so it ends with the file.
    while let (Some(n), Some(v)) = (packed.next(), packed.next()) {
        match (n, v) {
            (0, 0) => (x, y) = (0, y + 1),
            (0, 1) => break,
            (0, 2) => (x, y) = (x + usize::from(packed.next()?), y + usize::from(packed.next()?)),
            (0, n) => {
                for _ in 0..n {
                    set(x, y, packed.next()?);
                    x += 1;
                }
                if n % 2 == 1 {
                    packed.next();
                }
            }
            (n, v) => {
                for _ in 0..n {
                    set(x, y, v);
                    x += 1;
                }
            }
        }
        if y >= h {
            break;
        }
    }
    let total = u32::try_from(out.len()).ok()?;
    out.get_mut(2..6)?.copy_from_slice(&total.to_le_bytes());
    out.get_mut(30..34)?.copy_from_slice(&0_u32.to_le_bytes());
    out.get_mut(34..38)?.copy_from_slice(&u32::try_from(size).ok()?.to_le_bytes());
    Some(out)
}

fn slice_at(bytes: &[u8], offset: usize, len: usize) -> Option<&[u8]> {
    let end = offset.checked_add(len)?;
    bytes.get(offset..end)
}

fn u16_le_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let raw: [u8; 2] = slice_at(bytes, offset, 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(raw))
}

fn u32_le_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = slice_at(bytes, offset, 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(raw))
}

fn i32_le_at(bytes: &[u8], offset: usize) -> Option<i32> {
    let raw: [u8; 4] = slice_at(bytes, offset, 4)?.try_into().ok()?;
    Some(i32::from_le_bytes(raw))
}

fn zip_slice(bytes: &[u8], offset: usize, len: usize) -> Result<&[u8], WszError> {
    slice_at(bytes, offset, len).ok_or(WszError::MalformedZip("truncated ZIP structure"))
}

fn zip_u16_at(bytes: &[u8], offset: usize) -> Result<u16, WszError> {
    u16_le_at(bytes, offset).ok_or(WszError::MalformedZip("truncated ZIP integer"))
}

fn zip_u32_at(bytes: &[u8], offset: usize) -> Result<u32, WszError> {
    u32_le_at(bytes, offset).ok_or(WszError::MalformedZip("truncated ZIP integer"))
}

fn find_eocd(archive: &[u8]) -> Result<usize, WszError> {
    if archive.len() < EOCD_MIN_LEN {
        return Err(WszError::MalformedZip("archive is shorter than EOCD"));
    }

    let last_possible = archive.len() - EOCD_MIN_LEN;
    for position in (0..=last_possible).rev() {
        if u32_le_at(archive, position) != Some(EOCD_SIGNATURE) {
            continue;
        }
        let Some(comment_offset) = position.checked_add(20) else {
            continue;
        };
        let Some(comment_len) = u16_le_at(archive, comment_offset) else {
            continue;
        };
        let Some(end) = position
            .checked_add(EOCD_MIN_LEN)
            .and_then(|value| value.checked_add(usize::from(comment_len)))
        else {
            continue;
        };
        // Requiring the comment to end at EOF rejects trailing garbage rather
        // than silently accepting a second payload after the archive.
        if end == archive.len() {
            return Ok(position);
        }
    }

    Err(WszError::MalformedZip(
        "EOCD not found or trailing archive garbage",
    ))
}

fn central_directory(archive: &[u8]) -> Result<(usize, usize, usize), WszError> {
    let eocd = find_eocd(archive)?;

    if eocd >= 20 && u32_le_at(archive, eocd - 20) == Some(ZIP64_LOCATOR_SIGNATURE) {
        return Err(WszError::Zip64Unsupported);
    }

    let disk_number = zip_u16_at(archive, eocd + 4)?;
    let central_disk = zip_u16_at(archive, eocd + 6)?;
    let disk_entries = zip_u16_at(archive, eocd + 8)?;
    let total_entries = zip_u16_at(archive, eocd + 10)?;
    let central_size_raw = zip_u32_at(archive, eocd + 12)?;
    let central_offset_raw = zip_u32_at(archive, eocd + 16)?;

    if disk_number != 0 || central_disk != 0 || disk_entries != total_entries {
        return Err(WszError::MalformedZip("multi-disk ZIP is not supported"));
    }
    if total_entries == u16::MAX || central_size_raw == u32::MAX || central_offset_raw == u32::MAX {
        return Err(WszError::Zip64Unsupported);
    }

    let central_offset = usize::try_from(central_offset_raw)
        .map_err(|_| WszError::MalformedZip("central directory offset is too large"))?;
    let central_size = usize::try_from(central_size_raw)
        .map_err(|_| WszError::MalformedZip("central directory size is too large"))?;
    let central_end = central_offset
        .checked_add(central_size)
        .ok_or(WszError::MalformedZip("central directory bounds overflow"))?;
    if central_end != eocd {
        return Err(WszError::MalformedZip(
            "central directory does not adjoin EOCD",
        ));
    }

    Ok((central_offset, central_size, usize::from(total_entries)))
}

fn reject_zip64_extra(extra: &[u8]) -> Result<(), WszError> {
    let mut cursor = 0_usize;
    while cursor < extra.len() {
        let header = zip_slice(extra, cursor, 4)?;
        if header.len() != 4 {
            return Err(WszError::MalformedZip("truncated ZIP extra field"));
        }
        let id = zip_u16_at(extra, cursor)?;
        let len = usize::from(zip_u16_at(extra, cursor + 2)?);
        if id == ZIP64_EXTRA_ID {
            return Err(WszError::Zip64Unsupported);
        }
        cursor = cursor
            .checked_add(4)
            .and_then(|value| value.checked_add(len))
            .ok_or(WszError::MalformedZip("ZIP extra field bounds overflow"))?;
        if cursor > extra.len() {
            return Err(WszError::MalformedZip("truncated ZIP extra field"));
        }
    }
    Ok(())
}

fn local_record_footprint(
    archive: &[u8],
    local_offset_raw: u32,
    compressed_raw: u32,
    central_offset: usize,
) -> Result<u64, WszError> {
    let local_offset = usize::try_from(local_offset_raw)
        .map_err(|_| WszError::MalformedZip("local header offset is too large"))?;
    let local_hdr_end = local_offset
        .checked_add(LOCAL_HEADER_LEN)
        .ok_or(WszError::MalformedZip("local header bounds overflow"))?;
    if local_hdr_end > central_offset {
        return Err(WszError::MalformedZip(
            "local header lies outside file area",
        ));
    }
    if zip_u32_at(archive, local_offset)? != LOCAL_SIGNATURE {
        return Err(WszError::MalformedZip("bad local header signature"));
    }
    let local_name_len = u64::from(zip_u16_at(archive, local_offset + 26)?);
    let local_extra_len = u64::from(zip_u16_at(archive, local_offset + 28)?);
    (LOCAL_HEADER_LEN as u64)
        .checked_add(local_name_len)
        .and_then(|v| v.checked_add(local_extra_len))
        .and_then(|v| v.checked_add(u64::from(compressed_raw)))
        .ok_or(WszError::MalformedZip("local record bounds overflow"))
}

fn parse_central_directory(
    archive: &[u8],
    central_offset: usize,
    central_size: usize,
    entry_count: usize,
) -> Result<Vec<ParsedZipEntry>, WszError> {
    if entry_count > MAX_ENTRIES {
        return Err(WszError::Policy(SkinPolicyError::TooManyEntries));
    }
    let central_end = central_offset
        .checked_add(central_size)
        .ok_or(WszError::MalformedZip("central directory bounds overflow"))?;
    let mut cursor = central_offset;
    let mut entries = Vec::with_capacity(entry_count);

    for _ in 0..entry_count {
        zip_slice(archive, cursor, CENTRAL_HEADER_LEN)?;
        if zip_u32_at(archive, cursor)? != CENTRAL_SIGNATURE {
            return Err(WszError::MalformedZip("bad central directory signature"));
        }

        let flags = zip_u16_at(archive, cursor + 8)?;
        let method = zip_u16_at(archive, cursor + 10)?;
        let crc32 = zip_u32_at(archive, cursor + 16)?;
        let compressed_raw = zip_u32_at(archive, cursor + 20)?;
        let uncompressed_raw = zip_u32_at(archive, cursor + 24)?;
        let name_len = usize::from(zip_u16_at(archive, cursor + 28)?);
        let extra_len = usize::from(zip_u16_at(archive, cursor + 30)?);
        let comment_len = usize::from(zip_u16_at(archive, cursor + 32)?);
        let disk_start = zip_u16_at(archive, cursor + 34)?;
        let local_offset_raw = zip_u32_at(archive, cursor + 42)?;

        if compressed_raw == u32::MAX
            || uncompressed_raw == u32::MAX
            || local_offset_raw == u32::MAX
            || disk_start == u16::MAX
        {
            return Err(WszError::Zip64Unsupported);
        }
        if disk_start != 0 {
            return Err(WszError::MalformedZip("multi-disk ZIP entry"));
        }

        let name_offset = cursor
            .checked_add(CENTRAL_HEADER_LEN)
            .ok_or(WszError::MalformedZip("central header bounds overflow"))?;
        let extra_offset = name_offset
            .checked_add(name_len)
            .ok_or(WszError::MalformedZip("central name bounds overflow"))?;
        let comment_offset = extra_offset
            .checked_add(extra_len)
            .ok_or(WszError::MalformedZip("central extra bounds overflow"))?;
        let record_end = comment_offset
            .checked_add(comment_len)
            .ok_or(WszError::MalformedZip("central comment bounds overflow"))?;
        if record_end > central_end {
            return Err(WszError::MalformedZip("central entry exceeds directory"));
        }

        let name_bytes = zip_slice(archive, name_offset, name_len)?;
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| WszError::MalformedZip("entry name is not UTF-8"))?;
        if name.contains('\0') {
            return Err(WszError::MalformedZip("entry name contains NUL"));
        }
        reject_zip64_extra(zip_slice(archive, extra_offset, extra_len)?)?;

        if flags & 1 != 0 {
            return Err(WszError::EncryptedEntry(name.to_owned()));
        }
        if method != 0 && method != 8 {
            return Err(WszError::UnsupportedCompression(method));
        }

        let directory = is_directory_name(name);
        if directory && (compressed_raw != 0 || uncompressed_raw != 0) {
            return Err(WszError::MalformedZip("directory entry has payload"));
        }
        let policy_name = if directory {
            name.trim_end_matches(['/', '\\'])
        } else {
            name
        };

        let local_record_len =
            local_record_footprint(archive, local_offset_raw, compressed_raw, central_offset)?;

        entries.push(ParsedZipEntry {
            meta: ZipEntryMeta {
                name: policy_name.to_owned(),
                compressed_len: u64::from(compressed_raw),
                uncompressed_len: u64::from(uncompressed_raw),
                local_header_offset: u64::from(local_offset_raw),
                local_record_len,
                encrypted: flags & 1 != 0,
            },
            raw_name: name.to_owned(),
            flags,
            method,
            crc32,
            directory,
        });
        cursor = record_end;
    }

    if cursor != central_end {
        return Err(WszError::MalformedZip(
            "trailing bytes in central directory",
        ));
    }
    Ok(entries)
}

fn is_directory_name(name: &str) -> bool {
    name.ends_with('/') || name.ends_with('\\')
}

fn canonical_key(name: &str) -> Result<String, WszError> {
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(WszError::MalformedZip(
            "empty or control-character entry path",
        ));
    }

    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') || normalized.ends_with('/') {
        return Err(WszError::MalformedZip("non-relative entry path"));
    }

    let mut components = Vec::new();
    for component in normalized.split('/') {
        if component.is_empty() || component == "." || component == ".." || component.contains(':')
        {
            return Err(WszError::MalformedZip("unsafe entry path"));
        }
        components.push(component);
    }
    if components.is_empty() {
        return Err(WszError::MalformedZip("empty entry path"));
    }

    Ok(components.join("/").to_lowercase())
}

fn extension(key: &str) -> &str {
    key.rsplit_once('.').map_or("", |(_, extension)| extension)
}

fn unpack_entry(
    archive: &[u8],
    entry: &ParsedZipEntry,
    central_offset: usize,
    total_unpacked: &mut u64,
) -> Result<Vec<u8>, WszError> {
    let local_offset = usize::try_from(entry.meta.local_header_offset)
        .map_err(|_| WszError::MalformedZip("local header offset is too large"))?;
    if local_offset >= central_offset {
        return Err(WszError::MalformedZip(
            "local header lies outside file area",
        ));
    }
    zip_slice(archive, local_offset, LOCAL_HEADER_LEN)?;
    if zip_u32_at(archive, local_offset)? != LOCAL_SIGNATURE {
        return Err(WszError::MalformedZip("bad local header signature"));
    }

    let local_flags = zip_u16_at(archive, local_offset + 6)?;
    let local_method = zip_u16_at(archive, local_offset + 8)?;
    let local_crc = zip_u32_at(archive, local_offset + 14)?;
    let local_compressed_raw = zip_u32_at(archive, local_offset + 18)?;
    let local_uncompressed_raw = zip_u32_at(archive, local_offset + 22)?;
    let local_name_len = usize::from(zip_u16_at(archive, local_offset + 26)?);
    let local_extra_len = usize::from(zip_u16_at(archive, local_offset + 28)?);

    if local_compressed_raw == u32::MAX || local_uncompressed_raw == u32::MAX {
        return Err(WszError::Zip64Unsupported);
    }
    if local_flags != entry.flags || local_method != entry.method {
        return Err(WszError::MalformedZip(
            "local header flags or method mismatch",
        ));
    }

    let local_name_offset = local_offset
        .checked_add(LOCAL_HEADER_LEN)
        .ok_or(WszError::MalformedZip("local header bounds overflow"))?;
    let local_extra_offset = local_name_offset
        .checked_add(local_name_len)
        .ok_or(WszError::MalformedZip("local name bounds overflow"))?;
    let data_start = local_extra_offset
        .checked_add(local_extra_len)
        .ok_or(WszError::MalformedZip("local extra bounds overflow"))?;
    let local_name = zip_slice(archive, local_name_offset, local_name_len)?;
    if local_name != entry.raw_name.as_bytes() {
        return Err(WszError::MalformedZip("local and central names differ"));
    }
    reject_zip64_extra(zip_slice(archive, local_extra_offset, local_extra_len)?)?;

    // With a data descriptor, the local CRC and sizes are allowed to be zero;
    // the central directory remains the authoritative source in that case.
    if entry.flags & 0x0008 == 0
        && (local_crc != entry.crc32
            || u64::from(local_compressed_raw) != entry.meta.compressed_len
            || u64::from(local_uncompressed_raw) != entry.meta.uncompressed_len)
    {
        return Err(WszError::MalformedZip(
            "local and central sizes or CRC differ",
        ));
    }
    if entry.flags & 0x0008 != 0
        && ((local_crc != 0 && local_crc != entry.crc32)
            || (local_compressed_raw != 0
                && u64::from(local_compressed_raw) != entry.meta.compressed_len)
            || (local_uncompressed_raw != 0
                && u64::from(local_uncompressed_raw) != entry.meta.uncompressed_len))
    {
        return Err(WszError::MalformedZip("local descriptor values differ"));
    }

    let compressed_len = usize::try_from(entry.meta.compressed_len)
        .map_err(|_| WszError::MalformedZip("compressed entry is too large"))?;
    let data_end = data_start
        .checked_add(compressed_len)
        .ok_or(WszError::MalformedZip("compressed data bounds overflow"))?;
    if data_end > central_offset {
        return Err(WszError::MalformedZip(
            "entry data overlaps central directory",
        ));
    }
    let compressed = zip_slice(archive, data_start, compressed_len)?;

    if entry.method == 0 && entry.meta.compressed_len != entry.meta.uncompressed_len {
        return Err(WszError::MalformedZip(
            "stored entry has inconsistent lengths",
        ));
    }

    let remaining = MAX_UNPACKED_TOTAL
        .checked_sub(*total_unpacked)
        .ok_or_else(|| WszError::InflateLimitExceeded(entry.raw_name.clone()))?;
    let limit = entry
        .meta
        .uncompressed_len
        .min(MAX_ENTRY_BYTES)
        .min(remaining);

    match entry.method {
        0 => read_unpacked(
            io::Cursor::new(compressed),
            entry,
            limit,
            MAX_UNPACKED_TOTAL,
            total_unpacked,
        ),
        8 => read_unpacked(
            DeflateDecoder::new(compressed),
            entry,
            limit,
            MAX_UNPACKED_TOTAL,
            total_unpacked,
        ),
        method => Err(WszError::UnsupportedCompression(method)),
    }
}

fn read_unpacked<R: Read>(
    reader: R,
    entry: &ParsedZipEntry,
    limit: u64,
    max_total: u64,
    total_unpacked: &mut u64,
) -> Result<Vec<u8>, WszError> {
    // One extra byte is requested so an over-long stream is detected rather
    // than silently truncated by `Take`.
    let take_limit = limit
        .checked_add(1)
        .ok_or_else(|| WszError::InflateLimitExceeded(entry.raw_name.clone()))?;
    let mut limited = reader.take(take_limit);
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8192];

    loop {
        let count = limited.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let new_len = output
            .len()
            .checked_add(count)
            .ok_or_else(|| WszError::InflateLimitExceeded(entry.raw_name.clone()))?;
        let new_len_u64 = u64::try_from(new_len)
            .map_err(|_| WszError::InflateLimitExceeded(entry.raw_name.clone()))?;
        if new_len_u64 > limit || new_len_u64 > entry.meta.uncompressed_len {
            return Err(WszError::InflateLimitExceeded(entry.raw_name.clone()));
        }
        let running_total = (*total_unpacked)
            .checked_add(new_len_u64)
            .ok_or_else(|| WszError::InflateLimitExceeded(entry.raw_name.clone()))?;
        if running_total > max_total {
            return Err(WszError::InflateLimitExceeded(entry.raw_name.clone()));
        }
        let chunk = buffer
            .get(..count)
            .ok_or(WszError::MalformedZip("invalid decoder read length"))?;
        output.extend_from_slice(chunk);
    }

    let actual_len = u64::try_from(output.len())
        .map_err(|_| WszError::InflateLimitExceeded(entry.raw_name.clone()))?;
    if actual_len > entry.meta.uncompressed_len || actual_len > limit {
        return Err(WszError::InflateLimitExceeded(entry.raw_name.clone()));
    }
    if actual_len != entry.meta.uncompressed_len {
        return Err(WszError::MalformedZip("uncompressed length mismatch"));
    }

    *total_unpacked = (*total_unpacked)
        .checked_add(actual_len)
        .ok_or_else(|| WszError::InflateLimitExceeded(entry.raw_name.clone()))?;
    Ok(output)
}

/// Standard IEEE CRC-32, using the reflected `0xEDB8_8320` polynomial.
fn ieee_crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ CRC32_POLYNOMIAL;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[derive(Clone, Copy)]
struct BmpLayout {
    pixel_offset: usize,
    width: usize,
    height: usize,
    top_down: bool,
    bpp: u16,
    compression: u32,
    stride: usize,
    palette_offset: usize,
    palette_entries: usize,
    palette_entry_len: usize,
    red_mask: u32,
    green_mask: u32,
    blue_mask: u32,
    alpha_mask: u32,
}

fn bmp_byte(bytes: &[u8], offset: usize) -> Result<u8, WszError> {
    bytes
        .get(offset)
        .copied()
        .ok_or(WszError::MalformedBmp("truncated pixel data"))
}

#[allow(clippy::too_many_lines)]
fn parse_bmp_layout(bytes: &[u8]) -> Result<BmpLayout, WszError> {
    if slice_at(bytes, 0, 2) != Some(BMP_MAGIC) {
        return Err(WszError::MalformedBmp("missing BM signature"));
    }
    let pixel_offset = usize::try_from(
        u32_le_at(bytes, 10).ok_or(WszError::MalformedBmp("missing pixel offset"))?,
    )
    .map_err(|_| WszError::MalformedBmp("pixel offset is too large"))?;
    let dib_size =
        usize::try_from(u32_le_at(bytes, 14).ok_or(WszError::MalformedBmp("missing DIB header"))?)
            .map_err(|_| WszError::MalformedBmp("DIB header is too large"))?;

    let width;
    let height;
    let top_down;
    let bpp;
    let planes;
    let compression;
    let palette_offset;
    let palette_entry_len;
    let mut colors_used = 0_usize;
    let mut red_mask = 0_u32;
    let mut green_mask = 0_u32;
    let mut blue_mask = 0_u32;
    let mut alpha_mask = 0_u32;

    if dib_size == 12 {
        // BITMAPCOREHEADER uses 16-bit dimensions and three-byte palette
        // entries.  It has no compression field and is always bottom-up.
        width =
            usize::from(u16_le_at(bytes, 18).ok_or(WszError::MalformedBmp("missing core width"))?);
        height =
            usize::from(u16_le_at(bytes, 20).ok_or(WszError::MalformedBmp("missing core height"))?);
        top_down = false;
        planes = u16_le_at(bytes, 22).ok_or(WszError::MalformedBmp("missing core planes"))?;
        bpp = u16_le_at(bytes, 24).ok_or(WszError::MalformedBmp("missing core bpp"))?;
        compression = 0;
        palette_offset = 14_usize
            .checked_add(dib_size)
            .ok_or(WszError::MalformedBmp("core header bounds overflow"))?;
        palette_entry_len = 3;
    } else if dib_size >= 40 {
        let signed_width =
            i32_le_at(bytes, 18).ok_or(WszError::MalformedBmp("missing BMP width"))?;
        let signed_height =
            i32_le_at(bytes, 22).ok_or(WszError::MalformedBmp("missing BMP height"))?;
        if signed_width <= 0 || signed_height == 0 {
            return Err(WszError::MalformedBmp("invalid BMP dimensions"));
        }
        width = usize::try_from(signed_width)
            .map_err(|_| WszError::MalformedBmp("BMP width is too large"))?;
        let absolute_height = signed_height
            .checked_abs()
            .ok_or(WszError::MalformedBmp("invalid BMP height"))?;
        height = usize::try_from(absolute_height)
            .map_err(|_| WszError::MalformedBmp("BMP height is too large"))?;
        top_down = signed_height < 0;
        planes = u16_le_at(bytes, 26).ok_or(WszError::MalformedBmp("missing BMP planes"))?;
        bpp = u16_le_at(bytes, 28).ok_or(WszError::MalformedBmp("missing BMP bpp"))?;
        compression =
            u32_le_at(bytes, 30).ok_or(WszError::MalformedBmp("missing BMP compression"))?;
        colors_used = usize::try_from(
            u32_le_at(bytes, 46).ok_or(WszError::MalformedBmp("missing palette count"))?,
        )
        .map_err(|_| WszError::MalformedBmp("palette count is too large"))?;
        palette_offset = 14_usize
            .checked_add(dib_size)
            .ok_or(WszError::MalformedBmp("DIB header bounds overflow"))?;
        palette_entry_len = 4;

        if compression == 3 {
            if bpp != 32 {
                return Err(WszError::MalformedBmp("BI_BITFIELDS requires 32 bpp"));
            }
            if dib_size >= 52 {
                red_mask = u32_le_at(bytes, 54)
                    .ok_or(WszError::MalformedBmp("missing red bitfield mask"))?;
                green_mask = u32_le_at(bytes, 58)
                    .ok_or(WszError::MalformedBmp("missing green bitfield mask"))?;
                blue_mask = u32_le_at(bytes, 62)
                    .ok_or(WszError::MalformedBmp("missing blue bitfield mask"))?;
                if dib_size >= 56 {
                    alpha_mask = u32_le_at(bytes, 66)
                        .ok_or(WszError::MalformedBmp("missing alpha bitfield mask"))?;
                }
            } else if dib_size == 40 {
                // A 40-byte header stores the three masks immediately after
                // the header.  There is no standard alpha mask in this form.
                red_mask = u32_le_at(bytes, palette_offset)
                    .ok_or(WszError::MalformedBmp("missing red bitfield mask"))?;
                green_mask = u32_le_at(bytes, palette_offset + 4)
                    .ok_or(WszError::MalformedBmp("missing green bitfield mask"))?;
                blue_mask = u32_le_at(bytes, palette_offset + 8)
                    .ok_or(WszError::MalformedBmp("missing blue bitfield mask"))?;
                let masks_end = palette_offset
                    .checked_add(12)
                    .ok_or(WszError::MalformedBmp("bitfield bounds overflow"))?;
                if masks_end > pixel_offset {
                    return Err(WszError::MalformedBmp("bitfields overlap pixels"));
                }
            } else {
                return Err(WszError::MalformedBmp("short BI_BITFIELDS header"));
            }
        }
    } else {
        return Err(WszError::MalformedBmp("unsupported DIB header size"));
    }

    if width == 0 || height == 0 {
        return Err(WszError::MalformedBmp("empty BMP dimensions"));
    }
    if planes != 1 {
        return Err(WszError::MalformedBmp("invalid BMP plane count"));
    }
    match bpp {
        1 | 4 | 8 | 24 | 32 => {}
        _ => return Err(WszError::MalformedBmp("unsupported BMP bits per pixel")),
    }
    if compression != 0 && !(compression == 3 && bpp == 32) {
        return Err(WszError::MalformedBmp("unsupported BMP compression"));
    }
    if palette_offset > pixel_offset {
        return Err(WszError::MalformedBmp("pixel offset precedes the header"));
    }

    let palette_entries = if bpp <= 8 {
        let maximum = 1_usize
            .checked_shl(u32::from(bpp))
            .ok_or(WszError::MalformedBmp("invalid palette size"))?;
        let entries = if colors_used == 0 {
            maximum
        } else {
            colors_used
        };
        if entries > maximum {
            return Err(WszError::MalformedBmp("palette has too many entries"));
        }
        let palette_bytes = entries
            .checked_mul(palette_entry_len)
            .ok_or(WszError::MalformedBmp("palette bounds overflow"))?;
        let palette_end = palette_offset
            .checked_add(palette_bytes)
            .ok_or(WszError::MalformedBmp("palette bounds overflow"))?;
        if palette_end > pixel_offset || palette_end > bytes.len() {
            return Err(WszError::MalformedBmp("truncated BMP palette"));
        }
        entries
    } else {
        0
    };

    let row_bits = width
        .checked_mul(usize::from(bpp))
        .ok_or(WszError::MalformedBmp("row size overflow"))?;
    let stride = row_bits
        .checked_add(31)
        .map(|value| value / 32)
        .and_then(|value| value.checked_mul(4))
        .ok_or(WszError::MalformedBmp("row stride overflow"))?;
    let pixel_bytes = stride
        .checked_mul(height)
        .ok_or(WszError::MalformedBmp("pixel data size overflow"))?;
    let pixel_end = pixel_offset
        .checked_add(pixel_bytes)
        .ok_or(WszError::MalformedBmp("pixel data bounds overflow"))?;
    if pixel_end > bytes.len() {
        return Err(WszError::MalformedBmp("truncated BMP pixel data"));
    }

    Ok(BmpLayout {
        pixel_offset,
        width,
        height,
        top_down,
        bpp,
        compression,
        stride,
        palette_offset,
        palette_entries,
        palette_entry_len,
        red_mask,
        green_mask,
        blue_mask,
        alpha_mask,
    })
}

fn palette_pixel(bytes: &[u8], layout: &BmpLayout, index: usize) -> Result<[u8; 4], WszError> {
    if index >= layout.palette_entries {
        return Err(WszError::MalformedBmp(
            "pixel references missing palette entry",
        ));
    }
    let offset = index
        .checked_mul(layout.palette_entry_len)
        .and_then(|value| layout.palette_offset.checked_add(value))
        .ok_or(WszError::MalformedBmp("palette offset overflow"))?;
    let entry = slice_at(bytes, offset, layout.palette_entry_len)
        .ok_or(WszError::MalformedBmp("truncated palette entry"))?;
    let blue = *entry
        .first()
        .ok_or(WszError::MalformedBmp("missing palette blue"))?;
    let green = *entry
        .get(1)
        .ok_or(WszError::MalformedBmp("missing palette green"))?;
    let red = *entry
        .get(2)
        .ok_or(WszError::MalformedBmp("missing palette red"))?;
    Ok([red, green, blue, 255])
}

fn scale_channel(pixel: u32, mask: u32, zero_default: u8) -> u8 {
    if mask == 0 {
        return zero_default;
    }
    let shift = mask.trailing_zeros();
    let maximum = mask >> shift;
    let value = (pixel & mask) >> shift;
    let scaled = (u64::from(value) * 255 + u64::from(maximum) / 2) / u64::from(maximum);
    u8::try_from(scaled).unwrap_or(zero_default)
}

fn bmp_pixel(
    bytes: &[u8],
    layout: &BmpLayout,
    row_start: usize,
    x: usize,
) -> Result<[u8; 4], WszError> {
    match layout.bpp {
        1 => {
            let offset = row_start
                .checked_add(x / 8)
                .ok_or(WszError::MalformedBmp("pixel offset overflow"))?;
            let byte = bmp_byte(bytes, offset)?;
            let shift = 7_usize
                .checked_sub(x % 8)
                .ok_or(WszError::MalformedBmp("invalid bit position"))?;
            let index = usize::from((byte >> shift) & 1);
            palette_pixel(bytes, layout, index)
        }
        4 => {
            let offset = row_start
                .checked_add(x / 2)
                .ok_or(WszError::MalformedBmp("pixel offset overflow"))?;
            let byte = bmp_byte(bytes, offset)?;
            let nibble = if x.is_multiple_of(2) {
                byte >> 4
            } else {
                byte & 0x0f
            };
            palette_pixel(bytes, layout, usize::from(nibble))
        }
        8 => {
            let offset = row_start
                .checked_add(x)
                .ok_or(WszError::MalformedBmp("pixel offset overflow"))?;
            let index = usize::from(bmp_byte(bytes, offset)?);
            palette_pixel(bytes, layout, index)
        }
        24 => {
            let offset = x
                .checked_mul(3)
                .and_then(|value| row_start.checked_add(value))
                .ok_or(WszError::MalformedBmp("pixel offset overflow"))?;
            let blue = bmp_byte(bytes, offset)?;
            let green = bmp_byte(bytes, offset + 1)?;
            let red = bmp_byte(bytes, offset + 2)?;
            Ok([red, green, blue, 255])
        }
        32 => {
            let offset = x
                .checked_mul(4)
                .and_then(|value| row_start.checked_add(value))
                .ok_or(WszError::MalformedBmp("pixel offset overflow"))?;
            let raw = slice_at(bytes, offset, 4)
                .ok_or(WszError::MalformedBmp("truncated 32-bit pixel"))?;
            if layout.compression == 3 {
                let pixel = u32::from_le_bytes(
                    raw.try_into()
                        .map_err(|_| WszError::MalformedBmp("invalid 32-bit pixel"))?,
                );
                Ok([
                    scale_channel(pixel, layout.red_mask, 0),
                    scale_channel(pixel, layout.green_mask, 0),
                    scale_channel(pixel, layout.blue_mask, 0),
                    scale_channel(pixel, layout.alpha_mask, 255),
                ])
            } else {
                let blue = *raw
                    .first()
                    .ok_or(WszError::MalformedBmp("missing blue channel"))?;
                let green = *raw
                    .get(1)
                    .ok_or(WszError::MalformedBmp("missing green channel"))?;
                let red = *raw
                    .get(2)
                    .ok_or(WszError::MalformedBmp("missing red channel"))?;
                let alpha = *raw
                    .get(3)
                    .ok_or(WszError::MalformedBmp("missing alpha channel"))?;
                Ok([red, green, blue, alpha])
            }
        }
        _ => Err(WszError::MalformedBmp("unsupported BMP pixel format")),
    }
}

fn decode_bmp(bytes: &[u8]) -> Result<Vec<u8>, WszError> {
    let layout = parse_bmp_layout(bytes)?;
    let output_len = layout
        .width
        .checked_mul(layout.height)
        .and_then(|value| value.checked_mul(4))
        .ok_or(WszError::MalformedBmp("RGBA output size overflow"))?;
    let mut rgba = vec![0_u8; output_len];

    for (index, output_pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let y = index / layout.width;
        let x = index % layout.width;
        let source_y = if layout.top_down {
            y
        } else {
            y.checked_add(1)
                .and_then(|value| layout.height.checked_sub(value))
                .ok_or(WszError::MalformedBmp("invalid BMP row"))?
        };
        let row_start = source_y
            .checked_mul(layout.stride)
            .and_then(|value| layout.pixel_offset.checked_add(value))
            .ok_or(WszError::MalformedBmp("BMP row offset overflow"))?;
        let pixel = bmp_pixel(bytes, &layout, row_start, x)?;
        *output_pixel = pixel;
    }

    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    struct TestEntry {
        name: &'static str,
        data: Vec<u8>,
        method: u16,
        flags: u16,
        crc_override: Option<u32>,
        declared_len: Option<u32>,
    }

    impl TestEntry {
        fn new(name: &'static str, data: Vec<u8>, method: u16) -> Self {
            Self {
                name,
                data,
                method,
                flags: 0,
                crc_override: None,
                declared_len: None,
            }
        }
    }

    fn push_u16(output: &mut Vec<u8>, value: u16) {
        output.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(output: &mut Vec<u8>, value: u32) {
        output.extend_from_slice(&value.to_le_bytes());
    }

    fn compressed_bytes(data: &[u8], method: u16) -> Vec<u8> {
        if method == 8 {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap()
        } else {
            data.to_vec()
        }
    }

    fn make_zip(entries: &[TestEntry]) -> Vec<u8> {
        let mut output = Vec::new();
        let mut central = Vec::new();

        for entry in entries {
            let local_offset = u32::try_from(output.len()).unwrap();
            let compressed = compressed_bytes(&entry.data, entry.method);
            let compressed_len = u32::try_from(compressed.len()).unwrap();
            let uncompressed_len = entry
                .declared_len
                .unwrap_or_else(|| u32::try_from(entry.data.len()).unwrap());
            let crc = entry
                .crc_override
                .unwrap_or_else(|| ieee_crc32(&entry.data));
            let name = entry.name.as_bytes();
            let name_len = u16::try_from(name.len()).unwrap();

            push_u32(&mut output, LOCAL_SIGNATURE);
            push_u16(&mut output, 20);
            push_u16(&mut output, entry.flags);
            push_u16(&mut output, entry.method);
            push_u16(&mut output, 0);
            push_u16(&mut output, 0);
            push_u32(&mut output, crc);
            push_u32(&mut output, compressed_len);
            push_u32(&mut output, uncompressed_len);
            push_u16(&mut output, name_len);
            push_u16(&mut output, 0);
            output.extend_from_slice(name);
            output.extend_from_slice(&compressed);

            push_u32(&mut central, CENTRAL_SIGNATURE);
            push_u16(&mut central, 20);
            push_u16(&mut central, 20);
            push_u16(&mut central, entry.flags);
            push_u16(&mut central, entry.method);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u32(&mut central, crc);
            push_u32(&mut central, compressed_len);
            push_u32(&mut central, uncompressed_len);
            push_u16(&mut central, name_len);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u16(&mut central, 0);
            push_u32(&mut central, 0);
            push_u32(&mut central, local_offset);
            central.extend_from_slice(name);
        }

        let central_offset = u32::try_from(output.len()).unwrap();
        let central_size = u32::try_from(central.len()).unwrap();
        let entry_count = u16::try_from(entries.len()).unwrap();
        output.extend_from_slice(&central);
        push_u32(&mut output, EOCD_SIGNATURE);
        push_u16(&mut output, 0);
        push_u16(&mut output, 0);
        push_u16(&mut output, entry_count);
        push_u16(&mut output, entry_count);
        push_u32(&mut output, central_size);
        push_u32(&mut output, central_offset);
        push_u16(&mut output, 0);
        output
    }

    fn bmp_header(width: u32, height: u32, bpp: u16, image_size: u32) -> Vec<u8> {
        let mut output = Vec::new();
        output.extend_from_slice(BMP_MAGIC);
        push_u32(&mut output, 54 + image_size);
        push_u32(&mut output, 0);
        push_u32(&mut output, 54);
        push_u32(&mut output, 40);
        push_u32(&mut output, width);
        push_u32(&mut output, height);
        push_u16(&mut output, 1);
        push_u16(&mut output, bpp);
        push_u32(&mut output, 0);
        push_u32(&mut output, image_size);
        push_u32(&mut output, 0);
        push_u32(&mut output, 0);
        push_u32(&mut output, 0);
        push_u32(&mut output, 0);
        output
    }

    fn valid_bmp() -> Vec<u8> {
        let mut output = bmp_header(2, 2, 24, 16);
        // Bottom-up rows: blue/white, then red/green.  Each 2-pixel row has
        // two bytes of padding to its four-byte boundary.
        output.extend_from_slice(&[255, 0, 0, 255, 255, 255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0]);
        output
    }

    fn expect_error(result: Result<ParsedWszSkin, WszError>) -> WszError {
        match result {
            Ok(_) => panic!("expected archive parsing to fail"),
            Err(error) => error,
        }
    }

    #[test]
    fn parses_store_and_deflate_skins() {
        for method in [0_u16, 8_u16] {
            let bmp = valid_bmp();
            let text = b"pledit texture settings\n".to_vec();
            let entries = vec![
                TestEntry::new("skin/MAIN.BMP", bmp.clone(), method),
                TestEntry::new("pledit.txt", text.clone(), method),
                TestEntry::new("unknown.bin", vec![1, 2, 3], method),
            ];
            let parsed = parse_wsz_bytes(&make_zip(&entries)).unwrap();
            let decoded = parsed.bitmaps.get("main.bmp").unwrap();
            assert_eq!(decoded.rgba.len(), 16);
            assert_eq!(
                decoded.rgba.get(0..4).map(<[u8]>::to_vec),
                Some(vec![255, 0, 0, 255])
            );
            assert_eq!(
                parsed.text_sheets.get("pledit.txt").map(String::as_str),
                Some("pledit texture settings\n")
            );
            assert!(!parsed.bitmaps.contains_key("unknown.bin"));
            assert_eq!(
                parsed.total_unpacked,
                u64::try_from(bmp.len() + text.len()).unwrap()
            );
        }
    }

    #[test]
    fn unpacks_runs_and_stays_inside() {
        let make = |w: u32, h: u32, runs: &[u8]| {
            let mut b = bmp_header(w, h, 8, u32::try_from(runs.len()).unwrap());
            b[30] = 1;
            b.extend_from_slice(runs);
            b
        };
        // Five of 7, a new line, three single ones, the end.
        let out = plain_bmp(&make(5, 2, &[5, 7, 0, 0, 0, 3, 1, 2, 3, 0, 0, 1])).unwrap();
        assert_eq!(&out[54..], &[7, 7, 7, 7, 7, 0, 0, 0, 1, 2, 3, 0, 0, 0, 0, 0]);
        // Runs that go on past the side, jumps far away, and files cut anywhere.
        let wild = make(3, 2, &[255, 9, 255, 9, 0, 2, 255, 255, 255, 9, 0, 200, 1]);
        for n in 0..=wild.len() {
            if let Some(o) = plain_bmp(&wild[..n]) {
                assert_eq!(o.len(), 54 + 8);
            }
        }
        assert!(plain_bmp(&make(2049, 1, &[0, 1])).is_none() && plain_bmp(&make(u32::MAX, 1, &[0, 1])).is_none() && plain_bmp(&valid_bmp()).is_none());
    }

    #[test]
    fn rejects_zip_slip() {
        let entries = vec![TestEntry::new("../evil.bmp", valid_bmp(), 0)];
        assert!(parse_wsz_bytes(&make_zip(&entries)).is_err());
    }

    #[test]
    fn rejects_encrypted_entries() {
        let mut entry = TestEntry::new("pledit.txt", b"text".to_vec(), 0);
        entry.flags = 1;
        let error = expect_error(parse_wsz_bytes(&make_zip(&[entry])));
        assert!(matches!(error, WszError::EncryptedEntry(_)));
    }

    #[test]
    fn rejects_crc_mismatch() {
        let mut entry = TestEntry::new("pledit.txt", b"text".to_vec(), 0);
        entry.crc_override = Some(ieee_crc32(&entry.data) ^ 1);
        let error = expect_error(parse_wsz_bytes(&make_zip(&[entry])));
        assert!(matches!(error, WszError::CrcMismatch(_)));
    }

    #[test]
    fn stops_a_deflate_bomb_past_declared_length() {
        let mut entry = TestEntry::new("pledit.txt", vec![b'A'; 128 * 1024], 8);
        entry.declared_len = Some(1024);
        let error = expect_error(parse_wsz_bytes(&make_zip(&[entry])));
        assert!(matches!(error, WszError::InflateLimitExceeded(_)));
    }

    #[test]
    fn rejects_oversized_input_before_parsing() {
        let archive = vec![0_u8; MAX_ARCHIVE_BYTES + 1];
        assert!(parse_wsz_bytes(&archive).is_err());
    }

    #[test]
    fn leaves_out_large_bmp_during_policy_validation() {
        // No pixel buffer is supplied: a decoder ran before validation, this
        // would be a malformed-pixel error rather than the expected policy
        // error for the excessive dimension.
        let bmp = bmp_header(2049, 1, 24, 0);
        assert!(validate_bmp_header(&bmp).is_err());
        let entries = vec![TestEntry::new("main.bmp", bmp, 0)];
        assert!(parse_wsz_bytes(&make_zip(&entries)).unwrap().bitmaps.is_empty());
    }

    #[test]
    fn leaves_out_text_over_64_kib() {
        let text = vec![b'A'; 64 * 1024 + 1];
        let entries = vec![TestEntry::new("pledit.txt", text, 0)];
        assert!(parse_wsz_bytes(&make_zip(&entries)).unwrap().text_sheets.is_empty());
    }

    #[test]
    fn parses_directory_entries_cleanly() {
        let entries = vec![
            TestEntry::new("skin/", Vec::new(), 0),
            TestEntry::new("skin/pledit.txt", b"ok\n".to_vec(), 0),
        ];
        let parsed = parse_wsz_bytes(&make_zip(&entries)).unwrap();
        assert_eq!(
            parsed
                .text_sheets
                .get("pledit.txt")
                .map(String::as_str),
            Some("ok\n")
        );
        assert_eq!(parsed.total_unpacked, 3);
    }

    #[test]
    fn rejects_overlapping_local_records() {
        let mut zip = make_zip(&[
            TestEntry::new("a.txt", b"hello world".to_vec(), 0),
            TestEntry::new("b.txt", b"second file".to_vec(), 0),
        ]);
        // Point the second central directory entry at offset 0 so both local records overlap.
        let cd_pos = zip
            .windows(4)
            .rposition(|w| w == CENTRAL_SIGNATURE.to_le_bytes())
            .unwrap();
        zip[cd_pos + 42..cd_pos + 46].copy_from_slice(&0_u32.to_le_bytes());
        let error = expect_error(parse_wsz_bytes(&zip));
        assert!(matches!(
            error,
            WszError::Policy(SkinPolicyError::OverlappingRecords)
        ));
    }

    #[test]
    fn rejects_decoded_rgba_budget_over_64_mib() {
        // Five 1-bpp 2048x2048 BMPs (~512 KiB each uncompressed) expand to 5 * 16 MiB = 80 MiB RGBA (> 64 MiB cap).
        let mut bmp = Vec::new();
        let row_bytes = 2048_u32 / 8; // 256 bytes/row (4-byte aligned)
        let image_size = row_bytes * 2048;
        let pixel_offset = 54 + 8; // 2-color palette
        bmp.extend_from_slice(BMP_MAGIC);
        push_u32(&mut bmp, pixel_offset + image_size);
        push_u32(&mut bmp, 0);
        push_u32(&mut bmp, pixel_offset);
        push_u32(&mut bmp, 40);
        push_u32(&mut bmp, 2048);
        push_u32(&mut bmp, 2048);
        push_u16(&mut bmp, 1);
        push_u16(&mut bmp, 1);
        push_u32(&mut bmp, 0);
        push_u32(&mut bmp, image_size);
        push_u32(&mut bmp, 0);
        push_u32(&mut bmp, 0);
        push_u32(&mut bmp, 2);
        push_u32(&mut bmp, 0);
        bmp.extend_from_slice(&[0, 0, 0, 0, 255, 255, 255, 0]);
        bmp.resize((pixel_offset + image_size) as usize, 0);

        let entries = vec![
            TestEntry::new("main.bmp", bmp.clone(), 8),
            TestEntry::new("titlebar.bmp", bmp.clone(), 8),
            TestEntry::new("cbuttons.bmp", bmp.clone(), 8),
            TestEntry::new("text.bmp", bmp.clone(), 8),
            TestEntry::new("volume.bmp", bmp, 8),
        ];
        let error = expect_error(parse_wsz_bytes(&make_zip(&entries)));
        assert!(matches!(error, WszError::MalformedBmp(_)), "got {error:?}");
    }
}
