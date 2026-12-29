//! Resource-limit and format policy for untrusted `.wsz` skin archives.

use std::collections::HashSet;

use thiserror::Error;

use crate::safe_paths::{PathError, validate_single_path};

/// Maximum total uncompressed bytes accepted from one skin archive.
pub const MAX_UNPACKED_TOTAL: u64 = 16 * 1024 * 1024;
/// Maximum uncompressed bytes accepted for one archive entry.
pub const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum number of entries in one skin archive.
pub const MAX_ENTRIES: usize = 256;
/// Maximum permitted uncompressed/compressed byte ratio.
pub const MAX_COMPRESSION_RATIO: u64 = 1000;
/// Maximum absolute width or height of a bitmap.
pub const MAX_BMP_DIM: u32 = 2048;
/// Maximum UTF-8 text-sheet length in bytes.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// Highest valid numbered skin slot.
pub const MAX_SKIN_SLOT: u8 = 50;

const COMPRESSION_RATIO_THRESHOLD: u64 = 4096;
const BMP_HEADER_LEN: usize = 54;
const BMP_DIB_HEADER_LEN: u32 = 40;

/// Metadata needed to validate one ZIP local record without reading the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntryMeta {
    /// Entry name as stored in the archive.
    pub name: String,
    /// Compressed payload length.
    pub compressed_len: u64,
    /// Declared uncompressed payload length.
    pub uncompressed_len: u64,
    /// Offset of the local file header.
    pub local_header_offset: u64,
    /// Total length of the local record, including its header and payload.
    pub local_record_len: u64,
    /// Whether the entry is encrypted.
    pub encrypted: bool,
}

/// Errors produced by skin archive, image, text, and slot policy checks.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SkinPolicyError {
    /// An entry name failed the shared relative-path policy.
    #[error("invalid skin path: {0}")]
    InvalidPath(#[from] PathError),
    /// Two entry names collided case-insensitively.
    #[error("duplicate skin entry name: {0}")]
    DuplicateName(String),
    /// Two local ZIP records occupied overlapping byte ranges.
    #[error("overlapping ZIP local records")]
    OverlappingRecords,
    /// An encrypted entry was supplied.
    #[error("encrypted ZIP entries are not allowed")]
    EncryptedEntry,
    /// The archive exceeded the entry-count limit.
    #[error("too many ZIP entries")]
    TooManyEntries,
    /// One entry exceeded the uncompressed byte limit.
    #[error("ZIP entry exceeds the per-entry byte limit")]
    EntryTooLarge,
    /// The archive exceeded the total uncompressed byte limit.
    #[error("unpacked skin exceeds the total byte limit")]
    UnpackedTooLarge,
    /// An entry exceeded the permitted compression ratio.
    #[error("ZIP entry exceeds the compression-ratio limit")]
    CompressionRatio,
    /// A local record range overflowed `u64`.
    #[error("ZIP local record range overflows")]
    ZipRangeOverflow,
    /// A BMP header or its declared pixel range was invalid.
    #[error("invalid BMP header or pixel range")]
    InvalidBmp,
    /// A BMP was shorter than its declared structures.
    #[error("truncated BMP input")]
    TruncatedBmp,
    /// A text sheet exceeded 64 KiB.
    #[error("text sheet exceeds 64 KiB")]
    TextTooLarge,
    /// A text sheet was not valid UTF-8.
    #[error("text sheet is not valid UTF-8")]
    InvalidTextEncoding,
    /// A numbered skin slot was outside `1..=50`.
    #[error("skin slot must be in 1..=50")]
    InvalidSkinSlot,
}

/// The subset of BMP header fields needed by the skin renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BmpInfo {
    /// Positive bitmap width.
    pub width: u32,
    /// Absolute bitmap height.
    pub height: u32,
    /// Bits per pixel.
    pub bpp: u16,
    /// Offset of pixel data from the start of the file.
    pub data_offset: u32,
    /// Whether the source height was negative (top-down bitmap).
    pub top_down: bool,
}

/// A zero-trace numbered skin reference (no peer names, no timestamps).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkinRef {
    /// Numbered slot (`1..=50`); zero represents an unset default reference.
    pub slot: u8,
    /// Optional content digest of a local or opted-in museum skin (opaque bytes, never a peer name).
    pub digest: Option<[u8; 16]>,
}

/// Preferences for the numbered skin collection (zero names, zero timestamps).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NumberedSkinPrefs {
    /// Skin references in the numbered collection.
    pub skins: Vec<SkinRef>,
    /// Whether the user explicitly opted into external museum fetches; `false` by default.
    pub museum_opt_in: bool,
}

fn fold_name(value: &str) -> String {
    value.to_lowercase().replace('\u{03c2}', "\u{03c3}")
}

fn validate_record_ranges(ranges: &mut [(u64, u64)]) -> Result<(), SkinPolicyError> {
    ranges.sort_unstable_by_key(|range| range.0);
    let sorted: &[(u64, u64)] = ranges;
    let mut furthest_end: Option<u64> = None;
    for &(start, end) in sorted {
        if let Some(current_end) = furthest_end
            && start < current_end
        {
            return Err(SkinPolicyError::OverlappingRecords);
        }
        furthest_end = Some(match furthest_end {
            Some(current_end) => current_end.max(end),
            None => end,
        });
    }
    Ok(())
}

/// Validate directory metadata for an untrusted `.wsz` ZIP archive.
///
/// # Errors
///
/// Returns [`SkinPolicyError`] for unsafe or duplicate names, encrypted or
/// overlapping records, excessive counts or bytes, and excessive compression.
pub fn validate_wsz_directory(entries: &[ZipEntryMeta]) -> Result<(), SkinPolicyError> {
    if entries.len() > MAX_ENTRIES {
        return Err(SkinPolicyError::TooManyEntries);
    }

    let mut names: HashSet<String> = HashSet::new();
    let mut ranges = Vec::with_capacity(entries.len());
    let mut total_uncompressed = 0u64;
    for entry in entries {
        let path = validate_single_path(&entry.name)?;
        let normalized_name = path.as_relative_slash();
        if !names.insert(fold_name(&normalized_name)) {
            return Err(SkinPolicyError::DuplicateName(entry.name.clone()));
        }
        if entry.encrypted {
            return Err(SkinPolicyError::EncryptedEntry);
        }
        if entry.uncompressed_len > MAX_ENTRY_BYTES {
            return Err(SkinPolicyError::EntryTooLarge);
        }

        total_uncompressed = total_uncompressed
            .checked_add(entry.uncompressed_len)
            .ok_or(SkinPolicyError::UnpackedTooLarge)?;
        if total_uncompressed > MAX_UNPACKED_TOTAL {
            return Err(SkinPolicyError::UnpackedTooLarge);
        }

        if entry.uncompressed_len > COMPRESSION_RATIO_THRESHOLD {
            let permitted =
                u128::from(entry.compressed_len).saturating_mul(u128::from(MAX_COMPRESSION_RATIO));
            if u128::from(entry.uncompressed_len) > permitted {
                return Err(SkinPolicyError::CompressionRatio);
            }
        }

        let record_end = entry
            .local_header_offset
            .checked_add(entry.local_record_len)
            .ok_or(SkinPolicyError::ZipRangeOverflow)?;
        if entry.local_record_len != 0 {
            ranges.push((entry.local_header_offset, record_end));
        }
    }
    validate_record_ranges(&mut ranges)
}

fn read_array<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], SkinPolicyError> {
    let end = offset.checked_add(N).ok_or(SkinPolicyError::TruncatedBmp)?;
    let source = bytes
        .get(offset..end)
        .ok_or(SkinPolicyError::TruncatedBmp)?;
    source.try_into().map_err(|_| SkinPolicyError::TruncatedBmp)
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, SkinPolicyError> {
    Ok(u16::from_le_bytes(read_array::<2>(bytes, offset)?))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, SkinPolicyError> {
    Ok(u32::from_le_bytes(read_array::<4>(bytes, offset)?))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, SkinPolicyError> {
    Ok(i32::from_le_bytes(read_array::<4>(bytes, offset)?))
}

/// Validate a BMP header and its declared uncompressed pixel-data range.
///
/// # Errors
///
/// Returns [`SkinPolicyError`] for malformed headers, unsupported dimensions or
/// formats, truncated input, and overflowing or out-of-bounds pixel ranges.
pub fn validate_bmp_header(bytes: &[u8]) -> Result<BmpInfo, SkinPolicyError> {
    if bytes.len() < BMP_HEADER_LEN {
        return Err(SkinPolicyError::TruncatedBmp);
    }
    if !bytes.starts_with(b"BM") {
        return Err(SkinPolicyError::InvalidBmp);
    }

    let declared_file_size = read_u32(bytes, 2)?;
    let data_offset = read_u32(bytes, 10)?;
    let dib_size = read_u32(bytes, 14)?;
    if dib_size < BMP_DIB_HEADER_LEN {
        return Err(SkinPolicyError::InvalidBmp);
    }

    let signed_width = read_i32(bytes, 18)?;
    let signed_height = read_i32(bytes, 22)?;
    if signed_width <= 0 || signed_height == 0 {
        return Err(SkinPolicyError::InvalidBmp);
    }
    let width = u32::try_from(signed_width).map_err(|_| SkinPolicyError::InvalidBmp)?;
    let height_magnitude = signed_height
        .checked_abs()
        .ok_or(SkinPolicyError::InvalidBmp)?;
    let height = u32::try_from(height_magnitude).map_err(|_| SkinPolicyError::InvalidBmp)?;
    if width > MAX_BMP_DIM || height > MAX_BMP_DIM {
        return Err(SkinPolicyError::InvalidBmp);
    }

    let bpp = read_u16(bytes, 28)?;
    if !matches!(bpp, 1 | 4 | 8 | 24 | 32) {
        return Err(SkinPolicyError::InvalidBmp);
    }
    let compression = read_u32(bytes, 30)?;
    if !matches!(compression, 0 | 3) {
        return Err(SkinPolicyError::InvalidBmp);
    }
    let declared_image_size = read_u32(bytes, 34)?;

    let actual_len = u64::try_from(bytes.len()).map_err(|_| SkinPolicyError::InvalidBmp)?;
    let declared_total = u64::from(declared_file_size);
    let total_bound = if declared_total == 0 {
        actual_len
    } else {
        if declared_total > actual_len {
            return Err(SkinPolicyError::TruncatedBmp);
        }
        declared_total
    };
    let header_end = u64::from(dib_size)
        .checked_add(14)
        .ok_or(SkinPolicyError::InvalidBmp)?;
    if header_end > total_bound || header_end > actual_len {
        return Err(SkinPolicyError::InvalidBmp);
    }

    let data_offset_u64 = u64::from(data_offset);
    if data_offset_u64 < header_end {
        return Err(SkinPolicyError::InvalidBmp);
    }
    let row_bits = u64::from(width)
        .checked_mul(u64::from(bpp))
        .ok_or(SkinPolicyError::InvalidBmp)?;
    let row_words = row_bits
        .checked_add(31)
        .ok_or(SkinPolicyError::InvalidBmp)?
        / 32;
    let stride = row_words
        .checked_mul(4)
        .ok_or(SkinPolicyError::InvalidBmp)?;
    let computed_image_size = stride
        .checked_mul(u64::from(height))
        .ok_or(SkinPolicyError::InvalidBmp)?;
    let declared_image_size = u64::from(declared_image_size);
    let pixel_len = if declared_image_size == 0 {
        computed_image_size
    } else {
        if declared_image_size < computed_image_size {
            return Err(SkinPolicyError::InvalidBmp);
        }
        declared_image_size
    };
    let data_end = data_offset_u64
        .checked_add(pixel_len)
        .ok_or(SkinPolicyError::InvalidBmp)?;
    if data_end > total_bound || data_end > actual_len {
        return Err(SkinPolicyError::InvalidBmp);
    }

    Ok(BmpInfo {
        width,
        height,
        bpp,
        data_offset,
        top_down: signed_height < 0,
    })
}

/// Validate and borrow a UTF-8 text sheet no larger than 64 KiB.
///
/// # Errors
///
/// Returns [`SkinPolicyError`] if the sheet is too large or is not UTF-8.
pub fn validate_text_sheet(bytes: &[u8]) -> Result<&str, SkinPolicyError> {
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(SkinPolicyError::TextTooLarge);
    }
    std::str::from_utf8(bytes).map_err(|_| SkinPolicyError::InvalidTextEncoding)
}

/// Validate a numbered skin slot and return it unchanged.
///
/// # Errors
///
/// Returns [`SkinPolicyError::InvalidSkinSlot`] outside `1..=50`.
pub fn validate_skin_slot(slot: u8) -> Result<u8, SkinPolicyError> {
    if (1..=MAX_SKIN_SLOT).contains(&slot) {
        Ok(slot)
    } else {
        Err(SkinPolicyError::InvalidSkinSlot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(name: &str, uncompressed_len: u64) -> ZipEntryMeta {
        ZipEntryMeta {
            name: name.to_owned(),
            compressed_len: uncompressed_len,
            uncompressed_len,
            local_header_offset: 0,
            local_record_len: 0,
            encrypted: false,
        }
    }

    fn ranged_zip(name: &str, offset: u64, record_len: u64) -> ZipEntryMeta {
        ZipEntryMeta {
            local_header_offset: offset,
            local_record_len: record_len,
            ..zip(name, 0)
        }
    }

    fn put_bytes(bytes: &mut [u8], offset: usize, source: &[u8]) {
        if let Some(end) = offset.checked_add(source.len())
            && let Some(destination) = bytes.get_mut(offset..end)
        {
            destination.copy_from_slice(source);
        }
    }

    fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
        put_bytes(bytes, offset, &value.to_le_bytes());
    }

    fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
        put_bytes(bytes, offset, &value.to_le_bytes());
    }

    fn put_i32(bytes: &mut [u8], offset: usize, value: i32) {
        put_bytes(bytes, offset, &value.to_le_bytes());
    }

    fn bmp(width: i32, height: i32, bpp: u16, compression: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 58];
        put_bytes(&mut bytes, 0, b"BM");
        put_u32(&mut bytes, 2, 58);
        put_u32(&mut bytes, 10, 54);
        put_u32(&mut bytes, 14, 40);
        put_i32(&mut bytes, 18, width);
        put_i32(&mut bytes, 22, height);
        put_u16(&mut bytes, 26, 1);
        put_u16(&mut bytes, 28, bpp);
        put_u32(&mut bytes, 30, compression);
        put_u32(&mut bytes, 34, 4);
        bytes
    }

    #[test]
    fn rejects_zip_slip_and_duplicate_sheets() {
        assert!(validate_wsz_directory(&[zip("../outside", 0)]).is_err());
        assert!(validate_wsz_directory(&[zip("sheet.txt", 0), zip("SHEET.TXT", 0)]).is_err());
    }

    #[test]
    fn rejects_zip_bomb_ratio_and_total_cap() {
        let mut ratio = zip("bomb", 4097);
        ratio.compressed_len = 1;
        assert!(validate_wsz_directory(&[ratio]).is_err());

        let entries = vec![
            zip("a", MAX_ENTRY_BYTES),
            zip("b", MAX_ENTRY_BYTES),
            zip("c", MAX_ENTRY_BYTES),
            zip("d", MAX_ENTRY_BYTES),
            zip("e", 1),
        ];
        assert!(validate_wsz_directory(&entries).is_err());
    }

    #[test]
    fn enforces_entry_count_and_per_entry_cap() {
        assert!(validate_wsz_directory(&vec![zip("a", 0); MAX_ENTRIES + 1]).is_err());
        assert!(validate_wsz_directory(&[zip("a", MAX_ENTRY_BYTES + 1)]).is_err());
    }

    #[test]
    fn rejects_zip_quine_overlap_and_encrypted_entries() {
        assert!(
            validate_wsz_directory(&[ranged_zip("a", 10, 20), ranged_zip("b", 25, 20),]).is_err()
        );
        assert!(
            validate_wsz_directory(&[ranged_zip("a", 10, 20), ranged_zip("b", 30, 20),]).is_ok()
        );

        let mut encrypted = zip("a", 0);
        encrypted.encrypted = true;
        assert!(validate_wsz_directory(&[encrypted]).is_err());
    }

    #[test]
    fn accepts_ratio_boundary_and_empty_directory() {
        let mut boundary = zip("a", 4_096_000);
        boundary.compressed_len = 4096;
        assert!(validate_wsz_directory(&[boundary]).is_ok());
        assert!(validate_wsz_directory(&[]).is_ok());
    }

    #[test]
    fn validates_bmp_dimensions_formats_and_bounds() {
        let valid = bmp(1, 1, 24, 0);
        let info = validate_bmp_header(&valid);
        assert!(info.is_ok());
        if let Ok(info) = info {
            assert_eq!(info.width, 1);
            assert_eq!(info.height, 1);
            assert_eq!(info.bpp, 24);
            assert!(!info.top_down);
        }

        assert!(validate_bmp_header(&bmp(2049, 1, 24, 0)).is_err());
        assert!(validate_bmp_header(&bmp(1, -2049, 24, 0)).is_err());
        assert!(validate_bmp_header(&bmp(1, 1, 16, 0)).is_err());
        assert!(validate_bmp_header(&bmp(1, 1, 24, 1)).is_err());
        assert!(validate_bmp_header(&bmp(1, 1, 24, 2)).is_err());

        let mut truncated = bmp(1, 1, 32, 0);
        truncated.truncate(54);
        assert!(validate_bmp_header(&truncated).is_err());
        let mut bad_offset = bmp(1, 1, 32, 0);
        put_u32(&mut bad_offset, 10, u32::MAX);
        assert!(validate_bmp_header(&bad_offset).is_err());
    }

    #[test]
    fn accepts_top_down_bmp() {
        let info = validate_bmp_header(&bmp(1, -1, 32, 3));
        assert!(info.is_ok());
        if let Ok(info) = info {
            assert!(info.top_down);
            assert_eq!(info.height, 1);
        }
    }

    #[test]
    fn validates_text_size_and_encoding() {
        assert!(validate_text_sheet(&vec![b'a'; MAX_TEXT_BYTES + 1]).is_err());
        assert!(validate_text_sheet(&[0xff]).is_err());
        assert_eq!(validate_text_sheet(b"hello").ok(), Some("hello"));
    }

    #[test]
    fn validates_skin_slot_bounds_and_defaults() {
        assert_eq!(validate_skin_slot(1).ok(), Some(1));
        assert_eq!(validate_skin_slot(MAX_SKIN_SLOT).ok(), Some(MAX_SKIN_SLOT));
        assert!(validate_skin_slot(0).is_err());
        assert!(validate_skin_slot(MAX_SKIN_SLOT + 1).is_err());

        let skin = SkinRef::default();
        assert_eq!(skin.slot, 0);
        assert!(skin.digest.is_none());
        let prefs = NumberedSkinPrefs::default();
        assert!(prefs.skins.is_empty());
        assert!(!prefs.museum_opt_in);
    }
}
