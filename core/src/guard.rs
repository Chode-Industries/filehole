//! The guard for file names, by Amery Martinat, with his tests. disk.rs cleans names its own way, and then they have to get past this.
//! Hardening for untrusted relative paths and manifest-wide path collisions.

use std::collections::{BTreeMap, HashSet};

use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

pub const MAX_ENCODED_PATH_BYTES: usize = 4096;
pub const MAX_LAYOUT_ENTRIES: usize = 300_000;
pub const MAX_PATH_DEPTH: usize = 64;

const MAX_SEGMENT_BYTES: usize = 255;
const RESERVED_DEVICE_NAMES: &[&str] = &[
    "con",
    "prn",
    "aux",
    "nul",
    "com0",
    "com1",
    "com2",
    "com3",
    "com4",
    "com5",
    "com6",
    "com7",
    "com8",
    "com9",
    "lpt0",
    "lpt1",
    "lpt2",
    "lpt3",
    "lpt4",
    "lpt5",
    "lpt6",
    "lpt7",
    "lpt8",
    "lpt9",
    "conin$",
    "conout$",
    "com\u{00b9}",
    "com\u{00b2}",
    "com\u{00b3}",
    "lpt\u{00b9}",
    "lpt\u{00b2}",
    "lpt\u{00b3}",
];

/// A validated, NFC-normalized relative path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SafePath {
    segments: Vec<String>,
}

impl SafePath {
    /// Return the path with `/` separators and no leading separator.
    #[must_use]
    pub fn as_relative_slash(&self) -> String {
        self.segments.join("/")
    }

    /// Borrow the normalized path segments.
    #[must_use]
    pub fn segments(&self) -> &[String] {
        &self.segments
    }
}

/// An untrusted path entry supplied by a manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestPathEntry {
    /// Path exactly as supplied by the remote peer.
    pub raw_path: String,
    /// Whether this entry represents a directory.
    pub is_dir: bool,
    /// Whether this entry represents a symbolic link.
    pub is_symlink: bool,
    /// Declared file length in bytes.
    pub byte_len: u64,
}

/// A validated manifest entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedPathEntry {
    /// Normalized relative path.
    pub path: SafePath,
    /// Whether this entry represents a directory.
    pub is_dir: bool,
    /// Declared file length in bytes.
    pub byte_len: u64,
}

/// A manifest whose paths have passed all local and set-wide checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidatedManifest {
    /// Validated entries in their original order.
    pub entries: Vec<ValidatedPathEntry>,
    /// Trie used to detect file/ancestor collisions.
    pub trie: PathTrie,
}

/// Errors produced while validating untrusted paths.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PathError {
    /// The supplied path was empty.
    #[error("path is empty")]
    Empty,
    /// The path started with a path separator.
    #[error("path must not start with a separator")]
    LeadingSeparator,
    /// The path contained an empty segment.
    #[error("path contains an empty segment")]
    EmptySegment,
    /// The path contained a `.` segment.
    #[error("path contains a current-directory segment")]
    CurrentDirectory,
    /// The path contained a `..` segment.
    #[error("path contains a parent-directory segment")]
    ParentDirectory,
    /// The path started with a Windows drive prefix.
    #[error("Windows drive prefixes are not allowed")]
    DrivePrefix,
    /// The path started with a UNC prefix.
    #[error("UNC paths are not allowed")]
    UncPrefix,
    /// The path started with a Windows extended/device prefix.
    #[error("extended Windows path prefixes are not allowed")]
    ExtendedPrefix,
    /// A segment ended in a dot or ASCII space.
    #[error("path segments must not end in a dot or space")]
    TrailingDotOrSpace,
    /// A segment contained a colon (including NTFS ADS syntax).
    #[error("colons are not allowed in path segments")]
    Colon,
    /// A segment contained NUL, a C0 control, or DEL.
    #[error("control characters are not allowed in path segments")]
    ControlCharacter,
    /// A segment contained a bidi control or zero-width invisible.
    #[error("bidi and zero-width characters are not allowed in path segments")]
    InvisibleCharacter,
    /// A segment used a Windows reserved device name.
    #[error("Windows reserved device names are not allowed")]
    ReservedDeviceName,
    /// A segment used an 8.3 short-name tilde suffix.
    #[error("8.3 short-name patterns are not allowed")]
    ShortName,
    /// A segment exceeded 255 UTF-8 bytes.
    #[error("path segment exceeds 255 UTF-8 bytes")]
    SegmentTooLong,
    /// The path exceeded the maximum nesting depth.
    #[error("path exceeds maximum nesting depth")]
    TooDeep,
    /// The encoded path exceeded the total byte limit or overflowed its length calculation.
    #[error("encoded path exceeds the total byte limit")]
    PathTooLong,
    /// The manifest contained too many entries.
    #[error("manifest contains too many entries")]
    TooManyEntries,
    /// A manifest entry was a symbolic link.
    #[error("symbolic links are not allowed")]
    SymlinkNotAllowed,
    /// Two entries collided under one of the required path equivalence relations.
    #[error("duplicate or colliding path: {0}")]
    Duplicate(String),
    /// A file path was an ancestor of another entry, in either insertion order.
    #[error("file/directory prefix collision: {0}")]
    PrefixCollision(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathTerminal {
    File,
    Directory,
}

/// A segment trie used for manifest prefix-collision detection.
///
/// Keys are NFC-normalized and case-folded so prefix checks cannot be bypassed
/// with case or normalization variants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathTrie {
    children: BTreeMap<String, PathTrie>,
    terminal: Option<PathTerminal>,
}

impl PathTrie {
    /// Construct an empty trie.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Return whether this trie contains a terminal entry for `path`.
    #[must_use]
    #[allow(dead_code)]
    pub fn contains(&self, path: &SafePath) -> bool {
        let mut node = self;
        for segment in path.segments() {
            let key = trie_segment(segment);
            match node.children.get(&key) {
                Some(child) => node = child,
                None => return false,
            }
        }
        node.terminal.is_some()
    }

    fn insert(&mut self, path: &SafePath, is_dir: bool) -> Result<(), PathError> {
        let display = path.as_relative_slash();
        let mut node = self;
        for segment in path.segments() {
            if node.terminal == Some(PathTerminal::File) {
                return Err(PathError::PrefixCollision(display));
            }
            let key = trie_segment(segment);
            node = node.children.entry(key).or_default();
        }

        if node.terminal.is_some() {
            return Err(PathError::Duplicate(display));
        }
        if !is_dir && !node.children.is_empty() {
            return Err(PathError::PrefixCollision(display));
        }
        node.terminal = Some(if is_dir {
            PathTerminal::Directory
        } else {
            PathTerminal::File
        });
        Ok(())
    }
}

#[derive(Default)]
struct CollisionSets {
    exact: HashSet<String>,
    folded: HashSet<String>,
    nfc: HashSet<String>,
    folded_nfc: HashSet<String>,
}

impl CollisionSets {
    fn insert(&mut self, raw: &str, normalized: &str) -> Result<(), PathError> {
        insert_unique(&mut self.exact, raw.to_owned(), normalized)?;
        insert_unique(&mut self.folded, case_fold(raw), normalized)?;
        insert_unique(&mut self.nfc, normalized.to_owned(), normalized)?;
        insert_unique(
            &mut self.folded_nfc,
            nfc(&case_fold(normalized)),
            normalized,
        )?;
        Ok(())
    }
}

fn insert_unique(set: &mut HashSet<String>, key: String, display: &str) -> Result<(), PathError> {
    if set.insert(key) {
        Ok(())
    } else {
        Err(PathError::Duplicate(display.to_owned()))
    }
}

fn nfc(value: &str) -> String {
    value.nfc().collect()
}

fn case_fold(value: &str) -> String {
    value.to_lowercase().replace('\u{03c2}', "\u{03c3}")
}

fn trie_segment(segment: &str) -> String {
    nfc(&case_fold(segment))
}

fn validate_prefix(raw: &str) -> Result<(), PathError> {
    if raw.is_empty() {
        return Err(PathError::Empty);
    }
    if raw.starts_with("\\\\?\\")
        || raw.starts_with("//?/")
        || raw.starts_with("\\\\.\\")
        || raw.starts_with("//./")
    {
        return Err(PathError::ExtendedPrefix);
    }
    if raw.starts_with("\\\\") || raw.starts_with("//") {
        return Err(PathError::UncPrefix);
    }

    let mut chars = raw.chars();
    if matches!((chars.next(), chars.next()), (Some(first), Some(':')) if first.is_ascii_alphabetic()) {
        return Err(PathError::DrivePrefix);
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(PathError::LeadingSeparator);
    }
    Ok(())
}

fn validate_characters(value: &str) -> Result<(), PathError> {
    for ch in value.chars() {
        if ch == ':' {
            return Err(PathError::Colon);
        }
        if matches!(ch, '\u{0000}'..='\u{001f}' | '\u{007f}') {
            return Err(PathError::ControlCharacter);
        }
        if matches!(
            ch,
            '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        ) {
            return Err(PathError::InvisibleCharacter);
        }
    }
    Ok(())
}

fn is_reserved_device(stem: &str) -> bool {
    let folded = stem.to_lowercase();
    RESERVED_DEVICE_NAMES.contains(&folded.as_str())
}

fn has_short_name_suffix(stem: &str) -> bool {
    match stem.rsplit_once('~') {
        Some((_, suffix)) => {
            (1..=4).contains(&suffix.len()) && suffix.bytes().all(|byte| byte.is_ascii_digit())
        }
        None => false,
    }
}

fn validate_segment(raw: &str, normalized: &str) -> Result<(), PathError> {
    validate_characters(raw)?;
    validate_characters(normalized)?;

    if raw == "." || normalized == "." {
        return Err(PathError::CurrentDirectory);
    }
    if raw == ".." || normalized == ".." {
        return Err(PathError::ParentDirectory);
    }
    if raw.ends_with('.')
        || raw.ends_with(' ')
        || normalized.ends_with('.')
        || normalized.ends_with(' ')
    {
        return Err(PathError::TrailingDotOrSpace);
    }
    if raw.len() > MAX_SEGMENT_BYTES || normalized.len() > MAX_SEGMENT_BYTES {
        return Err(PathError::SegmentTooLong);
    }

    let stem = normalized.split('.').next().map_or("", |value| value);
    let stem = stem.trim_end_matches(['.', ' ']);
    if is_reserved_device(stem) {
        return Err(PathError::ReservedDeviceName);
    }
    if has_short_name_suffix(stem) {
        return Err(PathError::ShortName);
    }
    Ok(())
}

fn encoded_path_len(segments: &[String]) -> Option<usize> {
    let Some((first, rest)) = segments.split_first() else {
        return Some(0);
    };
    let mut total = first.len();
    for segment in rest {
        total = total.checked_add(1)?.checked_add(segment.len())?;
    }
    Some(total)
}

fn validate_path(raw: &str) -> Result<(SafePath, String), PathError> {
    validate_prefix(raw)?;
    let raw_segments: Vec<&str> = raw.split(['/', '\\']).collect();
    if raw_segments.iter().any(|segment| segment.is_empty()) {
        return Err(PathError::EmptySegment);
    }
    if raw_segments.len() > MAX_PATH_DEPTH {
        return Err(PathError::TooDeep);
    }

    let raw_canonical = raw_segments.join("/");
    let mut segments = Vec::with_capacity(raw_segments.len());
    for raw_segment in raw_segments {
        let normalized = nfc(raw_segment);
        validate_segment(raw_segment, &normalized)?;
        segments.push(normalized);
    }

    let encoded_len = encoded_path_len(&segments).ok_or(PathError::PathTooLong)?;
    if encoded_len > MAX_ENCODED_PATH_BYTES {
        return Err(PathError::PathTooLong);
    }
    Ok((SafePath { segments }, raw_canonical))
}

/// Validate one untrusted relative path and normalize its segments to NFC.
///
/// # Errors
///
/// Returns [`PathError`] when any path, segment, or encoding limit is violated.
pub fn validate_single_path(raw: &str) -> Result<SafePath, PathError> {
    validate_path(raw).map(|(path, _)| path)
}

/// Validate all manifest paths, including set-wide collisions and symlinks.
///
/// # Errors
///
/// Returns [`PathError`] for an invalid entry, too many entries, a symlink, a
/// duplicate/colliding path, or a file-ancestor prefix collision.
pub fn validate_manifest_paths(
    entries: &[ManifestPathEntry],
) -> Result<ValidatedManifest, PathError> {
    if entries.len() > MAX_LAYOUT_ENTRIES {
        return Err(PathError::TooManyEntries);
    }

    let mut validated = Vec::with_capacity(entries.len());
    let mut collisions = CollisionSets::default();
    let mut trie = PathTrie::new();
    for entry in entries {
        if entry.is_symlink {
            return Err(PathError::SymlinkNotAllowed);
        }
        let (path, raw_canonical) = validate_path(&entry.raw_path)?;
        let normalized = path.as_relative_slash();
        collisions.insert(&raw_canonical, &normalized)?;
        trie.insert(&path, entry.is_dir)?;
        validated.push(ValidatedPathEntry {
            path,
            is_dir: entry.is_dir,
            byte_len: entry.byte_len,
        });
    }
    Ok(ValidatedManifest {
        entries: validated,
        trie,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn file(raw: &str) -> ManifestPathEntry {
        ManifestPathEntry {
            raw_path: raw.to_owned(),
            is_dir: false,
            is_symlink: false,
            byte_len: 0,
        }
    }

    fn directory(raw: &str) -> ManifestPathEntry {
        ManifestPathEntry {
            is_dir: true,
            ..file(raw)
        }
    }

    fn assert_invalid(raw: &str) {
        assert!(validate_single_path(raw).is_err(), "accepted {raw:?}");
    }

    #[test]
    fn rejects_empty_and_leading_separator_paths() {
        for raw in &["", "/absolute", "\\absolute"] {
            assert_invalid(raw);
        }
    }

    #[test]
    fn rejects_empty_dot_and_parent_segments() {
        for raw in &["a//b", "a/", "./a", "a/./b", "../a", "a/../b", "a\\..\\b"] {
            assert_invalid(raw);
        }
    }

    #[test]
    fn rejects_drive_unc_and_extended_prefixes() {
        for raw in &[
            "C:\\windows",
            "C:relative",
            "c:/windows",
            "\\\\srv\\share",
            "//srv/share",
            "\\\\?\\C:\\windows",
            "\\\\.\\device",
        ] {
            assert_invalid(raw);
        }
    }

    #[test]
    fn rejects_trailing_dot_space_and_colons() {
        for raw in &["name.", "name ", "dir./file", "dir /file", "a:b", "a/b:c"] {
            assert_invalid(raw);
        }
    }

    #[test]
    fn rejects_controls_and_invisible_characters() {
        for raw in &[
            "a\u{0000}b",
            "a\u{0001}b",
            "a\u{001f}b",
            "a\u{007f}b",
            "a\u{200b}b",
            "a\u{200f}b",
            "a\u{202a}b",
            "a\u{202e}b",
            "a\u{2066}b",
            "a\u{2069}b",
            "a\u{feff}b",
        ] {
            assert_invalid(raw);
        }
    }

    #[test]
    fn rejects_reserved_device_names() {
        for raw in &[
            "CON",
            "con.txt",
            "PRN",
            "AUX",
            "NUL",
            "COM1",
            "COM9",
            "LPT1",
            "LPT9",
            "CONIN$",
            "CONOUT$",
            "COM\u{00b9}",
            "COM\u{00b2}",
            "COM\u{00b3}",
            "LPT\u{00b9}",
            "LPT\u{00b2}",
            "LPT\u{00b3}",
            "CON .txt",
        ] {
            assert_invalid(raw);
        }
    }

    #[test]
    fn rejects_short_name_tilde_suffixes() {
        for raw in &["PROGRA~1", "FILE~1.TXT", "a~1234", "a~1/b"] {
            assert_invalid(raw);
        }
        assert!(validate_single_path("a~12345").is_ok());
    }

    #[test]
    fn rejects_segment_depth_and_total_length_limits() {
        assert_invalid(&"a".repeat(256));
        assert_invalid(&vec!["a"; MAX_PATH_DEPTH + 1].join("/"));
        assert_invalid(&vec!["a".repeat(255); 17].join("/"));
    }

    #[test]
    fn rejects_excess_entries_and_symlinks() {
        let too_many = vec![file("a"); MAX_LAYOUT_ENTRIES + 1];
        assert!(validate_manifest_paths(&too_many).is_err());

        let mut link = file("a");
        link.is_symlink = true;
        assert!(validate_manifest_paths(&[link]).is_err());
    }

    #[test]
    fn rejects_exact_case_nfc_and_folded_nfc_collisions() {
        assert!(validate_manifest_paths(&[file("a/b"), file("a\\b")]).is_err());
        assert!(validate_manifest_paths(&[file("ReadMe"), file("readme")]).is_err());
        assert!(validate_manifest_paths(&[file("cafe\u{0301}"), file("caf\u{00e9}")]).is_err());
        assert!(validate_manifest_paths(&[file("CAFE\u{0301}"), file("caf\u{00e9}")]).is_err());
        assert!(validate_manifest_paths(&[file("\u{03c2}"), file("\u{03c3}")]).is_err());
    }

    #[test]
    fn rejects_file_prefix_collisions_in_either_order() {
        assert!(validate_manifest_paths(&[file("foo"), directory("foo/bar")]).is_err());
        assert!(validate_manifest_paths(&[directory("foo/bar"), file("foo")]).is_err());
        assert!(validate_manifest_paths(&[file("a/b/c"), file("a/b")]).is_err());
        assert!(validate_manifest_paths(&[file("a/b"), file("a/b/c")]).is_err());
    }

    #[test]
    fn accepts_directory_prefixes_and_normalizes_nfc() {
        let manifest =
            validate_manifest_paths(&[directory("a"), file("a/b"), file("cafe\u{0301}/file")]);
        assert!(manifest.is_ok());
        if let Ok(manifest) = manifest {
            assert_eq!(manifest.entries.len(), 3);
            if let Some(first) = manifest.entries.first() {
                assert!(manifest.trie.contains(&first.path));
            }
        }

        let path = validate_single_path("cafe\u{0301}/docs");
        assert!(path.is_ok());
        if let Ok(path) = path {
            assert_eq!(path.as_relative_slash(), "caf\u{00e9}/docs");
        }
        assert_eq!(validate_single_path("COM0.txt"), Err(PathError::ReservedDeviceName));
        assert_eq!(validate_single_path("lpt0"), Err(PathError::ReservedDeviceName));
    }

    proptest! {
        #[test]
        fn accepted_paths_are_normalized_and_bounded(raw in any::<String>()) {
            if let Ok(path) = validate_single_path(&raw) {
                let encoded = path.as_relative_slash();
                prop_assert!(encoded.len() <= MAX_ENCODED_PATH_BYTES);
                prop_assert!(path.segments().len() <= MAX_PATH_DEPTH);
                for segment in path.segments() {
                    let normalized: String = segment.nfc().collect();
                    prop_assert_eq!(normalized.as_str(), segment.as_str());
                    prop_assert!(segment.len() <= MAX_SEGMENT_BYTES);
                }
            }
        }

        #[test]
        fn validated_paths_reparse_to_the_same_path(raw in any::<String>()) {
            if let Ok(path) = validate_single_path(&raw) {
                let encoded = path.as_relative_slash();
                let reparsed = validate_single_path(&encoded);
                prop_assert!(reparsed.is_ok());
                if let Ok(reparsed) = reparsed {
                    prop_assert_eq!(path, reparsed);
                }
            }
        }
    }
}
