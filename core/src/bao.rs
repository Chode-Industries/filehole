//! Proofs for pieces: 1 MB each, provable every 16 KB. By Amery Martinat, with his tests. Only the names it takes from his other crates are declared here.
//!
//! Keyed-BLAKE3 Merkle tree over one piece (at most 1 MiB), with independently
//! provable 16 KiB groups.
//!
//! Every hash is `BLAKE3` in keyed mode under the room's `hash_key`, so a piece root
//! is meaningless outside the room and can never serve as a cross-room fingerprint
//! of a file.
//!
//! ```text
//! leaf(i)  = BLAKE3_k(0x00 || u16_be(i) || group_bytes)
//! node     = BLAKE3_k(0x01 || left || right)
//! root     = BLAKE3_k(0x02 || u32_be(piece_len) || top)
//! ```
//!
//! The tree is built level by level, pairing neighbours left to right; an unpaired
//! last node is promoted unchanged. A piece of `n` groups therefore has a proof of at
//! most `ceil(log2(n))` sibling hashes: 6 hashes (192 bytes) for a full 64-group
//! piece.
//!
//! The distinct first byte separates leaves, interior nodes and the root, the group
//! index inside the leaf pins each group to its position, and `piece_len` inside the
//! root pins the tree shape. Given `(piece_len, group_idx)` the number of siblings
//! and the side of each one are fully determined, and verification accepts nothing
//! else.

use subtle::ConstantTimeEq;

pub const PIECE_SIZE: usize = 1 << 20;
pub const GROUP_SIZE: usize = 16 << 10;
pub const GROUPS_PER_PIECE: usize = PIECE_SIZE / GROUP_SIZE;
pub const MAX_GROUP_PROOF_HASHES: usize = 6;

/// A 32-byte hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HashDigest(pub [u8; 32]);

/// Why something didn't check out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreCryptoError { MalformedInput(&'static str), AuthenticationFailed }
impl std::fmt::Display for CoreCryptoError { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{self:?}") } }

fn ct_eq32(a: &[u8; 32], b: &[u8; 32]) -> bool { a.ct_eq(b).into() }

const TAG_LEAF: u8 = 0x00;
const TAG_NODE: u8 = 0x01;
const TAG_ROOT: u8 = 0x02;

/// Sibling hashes authenticating one group against a piece root, ordered from the
/// leaf's sibling upward. At most [`MAX_GROUP_PROOF_HASHES`] entries.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GroupProof {
    /// Sibling hashes, bottom-up.
    pub sibling_hashes: Vec<HashDigest>,
}

/// Everything a holder of a whole piece needs to serve group proofs for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceOutboard {
    /// Exact piece length in bytes (`<= PIECE_SIZE`).
    pub piece_len: u32,
    /// Keyed-BLAKE3 piece root.
    pub root: HashDigest,
    /// Leaf hash of every group, in order.
    pub group_hashes: Vec<[u8; 32]>,
    /// Every level above the leaves, bottom-up and concatenated (the last entry is
    /// the top node). Empty for a single-group piece. Cached so that proofs can be
    /// served without the room `hash_key`.
    pub interior_hashes: Vec<[u8; 32]>,
}

fn leaf_hash(hash_key: &[u8; 32], group_idx: u16, group_bytes: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(hash_key);
    hasher.update(&[TAG_LEAF]);
    hasher.update(&group_idx.to_be_bytes());
    hasher.update(group_bytes);
    *hasher.finalize().as_bytes()
}

fn node_hash(hash_key: &[u8; 32], left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(hash_key);
    hasher.update(&[TAG_NODE]);
    hasher.update(left);
    hasher.update(right);
    *hasher.finalize().as_bytes()
}

fn root_hash(hash_key: &[u8; 32], piece_len: u32, top: &[u8; 32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(hash_key);
    hasher.update(&[TAG_ROOT]);
    hasher.update(&piece_len.to_be_bytes());
    hasher.update(top);
    *hasher.finalize().as_bytes()
}

/// Number of groups in a piece of `piece_len` bytes. An empty piece has one empty
/// group, so every piece has a root and a (zero-length) proof.
///
/// For every non-empty piece this equals `fh_core::group_count`, and the proof
/// length equals `fh_core::expected_proof_depth`. `fh-core` never schedules an
/// empty piece (its `group_count(0)` is 0); the one-empty-group convention here only
/// lets a zero-byte input be hashed and verified.
pub fn group_count(piece_len: u32) -> Result<usize, CoreCryptoError> {
    let len = usize::try_from(piece_len)
        .map_err(|_| CoreCryptoError::MalformedInput("piece exceeds 1 MiB"))?;
    if len > PIECE_SIZE {
        return Err(CoreCryptoError::MalformedInput("piece exceeds 1 MiB"));
    }
    Ok(len.div_ceil(GROUP_SIZE).max(1))
}

/// Exact byte length of group `group_idx` in a piece of `piece_len` bytes.
pub fn group_len(piece_len: u32, group_idx: u16) -> Result<usize, CoreCryptoError> {
    let groups = group_count(piece_len)?;
    let idx = usize::from(group_idx);
    if idx >= groups {
        return Err(CoreCryptoError::MalformedInput("group index out of range"));
    }
    let len = usize::try_from(piece_len)
        .map_err(|_| CoreCryptoError::MalformedInput("piece exceeds 1 MiB"))?;
    if idx + 1 < groups {
        Ok(GROUP_SIZE)
    } else {
        // Last group: whatever remains (0 only for the empty piece).
        Ok(len - idx * GROUP_SIZE)
    }
}

/// One step of the walk from a leaf to the top of the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// This node is a right child; its sibling is on the left.
    SiblingLeft,
    /// This node is a left child; its sibling is on the right.
    SiblingRight,
    /// This node is the unpaired last node of its level and is promoted unchanged.
    Promoted,
}

/// The step taken by node `idx` in a level of `width` nodes.
const fn step_at(idx: usize, width: usize) -> Step {
    if idx % 2 == 1 {
        Step::SiblingLeft
    } else if idx + 1 < width {
        Step::SiblingRight
    } else {
        Step::Promoted
    }
}

/// Exact number of sibling hashes in the proof for group `group_idx` of `groups`.
fn proof_len(groups: usize, group_idx: usize) -> usize {
    let mut width = groups;
    let mut idx = group_idx;
    let mut count = 0usize;
    while width > 1 {
        if step_at(idx, width) != Step::Promoted {
            count += 1;
        }
        idx /= 2;
        width = width.div_ceil(2);
    }
    count
}

/// Hash one level of the tree into the next.
fn next_level(hash_key: &[u8; 32], level: &[[u8; 32]]) -> Vec<[u8; 32]> {
    let mut next = Vec::with_capacity(level.len().div_ceil(2));
    for pair in level.chunks(2) {
        match pair {
            [left, right] => next.push(node_hash(hash_key, left, right)),
            [lone] => next.push(*lone),
            _ => {}
        }
    }
    next
}

/// Build every level above `leaves`.
///
/// Returns the concatenated interior levels (bottom-up) and the top node, which is
/// the single leaf itself when there is only one.
fn build_levels(hash_key: &[u8; 32], leaves: &[[u8; 32]]) -> (Vec<[u8; 32]>, Option<[u8; 32]>) {
    let mut interior = Vec::with_capacity(leaves.len());
    let mut level = leaves.to_vec();
    while level.len() > 1 {
        level = next_level(hash_key, &level);
        interior.extend_from_slice(&level);
    }
    (interior, level.first().copied())
}

/// Hash a whole piece into its root and per-group leaf hashes.
///
/// Accepts any length from 0 to [`PIECE_SIZE`], including a partial last group and a
/// group count that is not a power of two.
pub fn compute_piece_outboard(
    hash_key: &[u8; 32],
    piece_bytes: &[u8],
) -> Result<PieceOutboard, CoreCryptoError> {
    if piece_bytes.len() > PIECE_SIZE {
        return Err(CoreCryptoError::MalformedInput("piece exceeds 1 MiB"));
    }
    let piece_len = u32::try_from(piece_bytes.len())
        .map_err(|_| CoreCryptoError::MalformedInput("piece exceeds 1 MiB"))?;

    let mut group_hashes: Vec<[u8; 32]> = Vec::with_capacity(GROUPS_PER_PIECE);
    if piece_bytes.is_empty() {
        group_hashes.push(leaf_hash(hash_key, 0, &[]));
    } else {
        for (idx, group) in piece_bytes.chunks(GROUP_SIZE).enumerate() {
            let idx = u16::try_from(idx)
                .map_err(|_| CoreCryptoError::MalformedInput("group index out of range"))?;
            group_hashes.push(leaf_hash(hash_key, idx, group));
        }
    }

    let (interior_hashes, top) = build_levels(hash_key, &group_hashes);
    let top = top.ok_or(CoreCryptoError::MalformedInput("piece has no groups"))?;
    Ok(PieceOutboard {
        piece_len,
        root: HashDigest(root_hash(hash_key, piece_len, &top)),
        group_hashes,
        interior_hashes,
    })
}

impl PieceOutboard {
    /// Number of groups in this piece.
    #[cfg(test)]
    pub fn group_count(&self) -> usize {
        self.group_hashes.len()
    }

    /// Node `idx` of tree level `level`, where level 0 is the leaves and
    /// `interior_offset` is where that level starts inside `interior_hashes`.
    fn node(&self, level: usize, interior_offset: usize, idx: usize) -> Option<&[u8; 32]> {
        if level == 0 {
            self.group_hashes.get(idx)
        } else {
            self.interior_hashes.get(interior_offset.checked_add(idx)?)
        }
    }

    /// Build the sibling proof for group `group_idx` from the cached tree levels.
    pub fn proof_for_group(&self, group_idx: u16) -> Result<GroupProof, CoreCryptoError> {
        const INCONSISTENT: CoreCryptoError =
            CoreCryptoError::MalformedInput("outboard does not match its piece length");

        let groups = group_count(self.piece_len)?;
        if self.group_hashes.len() != groups {
            return Err(INCONSISTENT);
        }
        let mut idx = usize::from(group_idx);
        if idx >= groups {
            return Err(CoreCryptoError::MalformedInput("group index out of range"));
        }

        let mut sibling_hashes = Vec::with_capacity(MAX_GROUP_PROOF_HASHES);
        let mut width = groups;
        let mut level = 0usize;
        let mut interior_offset = 0usize;
        while width > 1 {
            let sibling_idx = match step_at(idx, width) {
                Step::SiblingLeft => idx.checked_sub(1),
                Step::SiblingRight => idx.checked_add(1),
                Step::Promoted => None,
            };
            if let Some(sibling_idx) = sibling_idx {
                let sibling = self
                    .node(level, interior_offset, sibling_idx)
                    .ok_or(INCONSISTENT)?;
                sibling_hashes.push(HashDigest(*sibling));
            }
            // Level 1 starts at interior offset 0; each later level follows the last.
            if level > 0 {
                interior_offset += width;
            }
            level += 1;
            idx /= 2;
            width = width.div_ceil(2);
        }
        Ok(GroupProof { sibling_hashes })
    }
}

/// The part of a frame for groups `first..first+n`: each group's bytes, then its proof.
pub fn pack(piece: &[u8], tree: &PieceOutboard, first: u16, n: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(n as usize * (GROUP_SIZE + 32 * MAX_GROUP_PROOF_HASHES));
    for g in first..first + n {
        let (Ok(p), Some(b)) = (tree.proof_for_group(g), piece.chunks(GROUP_SIZE).nth(g as usize)) else { break };
        out.extend_from_slice(b);
        for h in &p.sibling_hashes { out.extend_from_slice(&h.0) }
    }
    out
}

/// Takes such a part to bits and checks every group against the piece's root. None if anything at all is off.
/// Gives (group, bytes) for each.
pub fn unpack<'a>(hash_key: &[u8; 32], root: &[u8; 32], piece_len: u32, first: u16, mut part: &'a [u8]) -> Option<Vec<(u16, &'a [u8])>> {
    let groups = group_count(piece_len).ok()?;
    let (mut out, mut g) = (Vec::new(), first);
    while !part.is_empty() {
        let n = group_len(piece_len, g).ok()?;
        let hashes = proof_len(groups, g as usize);
        let (bytes, rest) = part.split_at_checked(n)?;
        let (proof, rest) = rest.split_at_checked(hashes * 32)?;
        let proof = GroupProof { sibling_hashes: proof.as_chunks::<32>().0.iter().map(|h| HashDigest(*h)).collect() };
        verify_group_proof(hash_key, HashDigest(*root), piece_len, g, bytes, &proof).ok()?;
        out.push((g, bytes));
        part = rest;
        g += 1;
    }
    (!out.is_empty()).then_some(out)
}

/// Verify that `group_bytes` is group `group_idx` of the piece with root
/// `expected_root` and length `piece_len`.
///
/// Rejects, before any tree hashing: a piece longer than 1 MiB, an out-of-range
/// group index, a group whose length is not exactly what `(piece_len, group_idx)`
/// dictates, and a proof whose sibling count is not exactly what that position
/// dictates. Then recomputes the root with each sibling on its dictated side and
/// compares in constant time.
pub fn verify_group_proof(
    hash_key: &[u8; 32],
    expected_root: HashDigest,
    piece_len: u32,
    group_idx: u16,
    group_bytes: &[u8],
    proof: &GroupProof,
) -> Result<(), CoreCryptoError> {
    let groups = group_count(piece_len)?;
    let expected_group_len = group_len(piece_len, group_idx)?;
    if group_bytes.len() != expected_group_len {
        return Err(CoreCryptoError::MalformedInput("group length mismatch"));
    }
    let mut idx = usize::from(group_idx);
    if proof.sibling_hashes.len() != proof_len(groups, idx) {
        return Err(CoreCryptoError::MalformedInput(
            "group proof has the wrong number of sibling hashes",
        ));
    }

    let mut acc = leaf_hash(hash_key, group_idx, group_bytes);
    let mut siblings = proof.sibling_hashes.iter();
    let mut width = groups;
    while width > 1 {
        match step_at(idx, width) {
            Step::SiblingLeft => {
                let sibling = siblings.next().ok_or(CoreCryptoError::MalformedInput(
                    "group proof has the wrong number of sibling hashes",
                ))?;
                acc = node_hash(hash_key, &sibling.0, &acc);
            }
            Step::SiblingRight => {
                let sibling = siblings.next().ok_or(CoreCryptoError::MalformedInput(
                    "group proof has the wrong number of sibling hashes",
                ))?;
                acc = node_hash(hash_key, &acc, &sibling.0);
            }
            Step::Promoted => {}
        }
        idx /= 2;
        width = width.div_ceil(2);
    }
    if siblings.next().is_some() {
        return Err(CoreCryptoError::MalformedInput(
            "group proof has the wrong number of sibling hashes",
        ));
    }

    let root = root_hash(hash_key, piece_len, &acc);
    if ct_eq32(&root, &expected_root.0) {
        Ok(())
    } else {
        Err(CoreCryptoError::AuthenticationFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [0x6B; 32];
    const SIZES: [usize; 8] = [0, 1, 16_384, 16_385, 32_768, 49_152, 100_000, 1_048_576];

    fn piece(len: usize) -> Vec<u8> {
        // Position-dependent so that swapped groups hash differently.
        (0..len)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect()
    }

    fn group_of(data: &[u8], idx: usize) -> &[u8] {
        let start = idx * GROUP_SIZE;
        let end = (start + GROUP_SIZE).min(data.len());
        &data[start.min(data.len())..end]
    }

    /// Reference root by direct recursion (RFC 6962 split at the largest power of
    /// two below `n`), independent of the level-by-level builder.
    fn reference_top(key: &[u8; 32], leaves: &[[u8; 32]]) -> [u8; 32] {
        if leaves.len() == 1 {
            return leaves[0];
        }
        let mut split = 1usize;
        while split * 2 < leaves.len() {
            split *= 2;
        }
        let left = reference_top(key, &leaves[..split]);
        let right = reference_top(key, &leaves[split..]);
        node_hash(key, &left, &right)
    }

    #[test]
    fn group_geometry() {
        assert_eq!(GROUPS_PER_PIECE, 64);
        for (len, groups, last) in [
            (0u32, 1usize, 0usize),
            (1, 1, 1),
            (16_384, 1, 16_384),
            (16_385, 2, 1),
            (32_768, 2, 16_384),
            (49_152, 3, 16_384),
            (100_000, 7, 1_696),
            (1_048_576, 64, 16_384),
        ] {
            assert_eq!(group_count(len), Ok(groups), "len={len}");
            assert_eq!(group_len(len, (groups - 1) as u16), Ok(last), "len={len}");
            if groups > 1 {
                assert_eq!(group_len(len, 0), Ok(GROUP_SIZE));
            }
            assert!(group_len(len, groups as u16).is_err());
        }
        assert!(group_count(1_048_577).is_err());
    }

    #[test]
    fn proof_lengths_never_exceed_six_hashes() {
        for groups in 1usize..=64 {
            for idx in 0..groups {
                let len = proof_len(groups, idx);
                assert!(len <= MAX_GROUP_PROOF_HASHES, "groups={groups} idx={idx}");
                if groups.is_power_of_two() {
                    assert_eq!(len, groups.trailing_zeros() as usize);
                }
            }
        }
        assert_eq!(proof_len(64, 0), 6);
        assert_eq!(proof_len(1, 0), 0);
        // 7 groups: the lone 7th leaf is promoted once, so its proof is shorter.
        assert_eq!(proof_len(7, 0), 3);
        assert_eq!(proof_len(7, 6), 2);
        // 3 groups: leaf 2 is promoted past the first level.
        assert_eq!(proof_len(3, 2), 1);
    }

    #[test]
    fn every_group_of_every_size_proves_and_verifies() {
        for len in SIZES {
            let data = piece(len);
            let ob = compute_piece_outboard(&KEY, &data).unwrap();
            assert_eq!(ob.piece_len as usize, len);
            let groups = group_count(len as u32).unwrap();
            assert_eq!(ob.group_count(), groups);

            for idx in 0..groups {
                let proof = ob.proof_for_group(idx as u16).unwrap();
                assert!(proof.sibling_hashes.len() <= MAX_GROUP_PROOF_HASHES);
                assert_eq!(proof.sibling_hashes.len(), proof_len(groups, idx));
                verify_group_proof(
                    &KEY,
                    ob.root,
                    ob.piece_len,
                    idx as u16,
                    group_of(&data, idx),
                    &proof,
                )
                .unwrap_or_else(|e| panic!("len={len} idx={idx}: {e}"));
            }
            assert!(ob.proof_for_group(groups as u16).is_err());
        }
    }

    #[test]
    fn level_builder_matches_the_recursive_reference_for_all_group_counts() {
        for groups in 1usize..=64 {
            let leaves: Vec<[u8; 32]> = (0..groups)
                .map(|i| leaf_hash(&KEY, i as u16, &[i as u8]))
                .collect();
            let (interior, top) = build_levels(&KEY, &leaves);
            assert_eq!(
                top.unwrap(),
                reference_top(&KEY, &leaves),
                "groups={groups}"
            );
            // Interior node count: every level above the leaves.
            let mut expected = 0usize;
            let mut width = groups;
            while width > 1 {
                width = width.div_ceil(2);
                expected += width;
            }
            assert_eq!(interior.len(), expected, "groups={groups}");
        }
    }

    #[test]
    fn a_full_piece_proof_is_192_bytes() {
        let data = piece(PIECE_SIZE);
        let ob = compute_piece_outboard(&KEY, &data).unwrap();
        for idx in [0u16, 1, 31, 32, 63] {
            let proof = ob.proof_for_group(idx).unwrap();
            assert_eq!(proof.sibling_hashes.len(), 6);
            assert_eq!(proof.sibling_hashes.len() * 32, 192);
        }
    }

    #[test]
    fn one_bit_flip_in_the_group_is_rejected() {
        for len in SIZES {
            if len == 0 {
                continue;
            }
            let data = piece(len);
            let ob = compute_piece_outboard(&KEY, &data).unwrap();
            let groups = group_count(len as u32).unwrap();
            for idx in [0, groups / 2, groups - 1] {
                let proof = ob.proof_for_group(idx as u16).unwrap();
                let good = group_of(&data, idx);
                for pos in [0, good.len() / 2, good.len() - 1] {
                    let mut bad = good.to_vec();
                    bad[pos] ^= 0x01;
                    assert_eq!(
                        verify_group_proof(&KEY, ob.root, ob.piece_len, idx as u16, &bad, &proof),
                        Err(CoreCryptoError::AuthenticationFailed),
                        "len={len} idx={idx} pos={pos}"
                    );
                }
            }
        }
    }

    #[test]
    fn wrong_group_index_is_rejected() {
        let data = piece(100_000);
        let ob = compute_piece_outboard(&KEY, &data).unwrap();
        let groups = ob.group_count();
        for idx in 0..groups {
            let proof = ob.proof_for_group(idx as u16).unwrap();
            let bytes = group_of(&data, idx);
            for claimed in 0..groups {
                if claimed == idx {
                    continue;
                }
                // Either the shape check or the root comparison must refuse it.
                assert!(
                    verify_group_proof(&KEY, ob.root, ob.piece_len, claimed as u16, bytes, &proof)
                        .is_err(),
                    "idx={idx} claimed={claimed}"
                );
            }
        }

        // Same shape, same sibling count, different position: only the hash can
        // tell. Groups 0 and 1 of a full piece are each other's siblings.
        let data = piece(PIECE_SIZE);
        let ob = compute_piece_outboard(&KEY, &data).unwrap();
        let proof0 = ob.proof_for_group(0).unwrap();
        assert_eq!(
            verify_group_proof(&KEY, ob.root, ob.piece_len, 1, group_of(&data, 0), &proof0),
            Err(CoreCryptoError::AuthenticationFailed)
        );
        assert_eq!(
            verify_group_proof(&KEY, ob.root, ob.piece_len, 2, group_of(&data, 0), &proof0),
            Err(CoreCryptoError::AuthenticationFailed)
        );
    }

    #[test]
    fn wrong_hash_key_is_rejected_and_roots_are_room_private() {
        for len in SIZES {
            let data = piece(len);
            let ob = compute_piece_outboard(&KEY, &data).unwrap();
            let mut other_key = KEY;
            other_key[0] ^= 1;
            let other = compute_piece_outboard(&other_key, &data).unwrap();
            assert_ne!(ob.root, other.root, "len={len}");
            assert_ne!(ob.group_hashes, other.group_hashes, "len={len}");

            let proof = ob.proof_for_group(0).unwrap();
            assert_eq!(
                verify_group_proof(
                    &other_key,
                    ob.root,
                    ob.piece_len,
                    0,
                    group_of(&data, 0),
                    &proof
                ),
                Err(CoreCryptoError::AuthenticationFailed),
                "len={len}"
            );
        }
        // Not plain BLAKE3 either.
        let ob = compute_piece_outboard(&KEY, b"file").unwrap();
        assert_ne!(ob.root.0, *blake3::hash(b"file").as_bytes());
    }

    #[test]
    fn malformed_proofs_and_lengths_are_rejected() {
        let data = piece(100_000);
        let ob = compute_piece_outboard(&KEY, &data).unwrap();
        let proof = ob.proof_for_group(2).unwrap();
        let bytes = group_of(&data, 2);
        verify_group_proof(&KEY, ob.root, ob.piece_len, 2, bytes, &proof).unwrap();

        let shape = Err(CoreCryptoError::MalformedInput(
            "group proof has the wrong number of sibling hashes",
        ));
        // One sibling too few, one too many.
        let mut short = proof.clone();
        short.sibling_hashes.pop();
        assert_eq!(
            verify_group_proof(&KEY, ob.root, ob.piece_len, 2, bytes, &short),
            shape
        );
        let mut long = proof.clone();
        long.sibling_hashes.push(HashDigest([0u8; 32]));
        assert_eq!(
            verify_group_proof(&KEY, ob.root, ob.piece_len, 2, bytes, &long),
            shape
        );
        // Reordered siblings (orientation and order both matter).
        let mut swapped = proof.clone();
        swapped.sibling_hashes.swap(0, 1);
        assert_eq!(
            verify_group_proof(&KEY, ob.root, ob.piece_len, 2, bytes, &swapped),
            Err(CoreCryptoError::AuthenticationFailed)
        );
        // One flipped bit in each sibling.
        for i in 0..proof.sibling_hashes.len() {
            let mut bad = proof.clone();
            bad.sibling_hashes[i].0[31] ^= 0x80;
            assert_eq!(
                verify_group_proof(&KEY, ob.root, ob.piece_len, 2, bytes, &bad),
                Err(CoreCryptoError::AuthenticationFailed),
                "sibling {i}"
            );
        }
        // Wrong group length, wrong piece length, wrong root.
        assert_eq!(
            verify_group_proof(
                &KEY,
                ob.root,
                ob.piece_len,
                2,
                &bytes[..bytes.len() - 1],
                &proof
            ),
            Err(CoreCryptoError::MalformedInput("group length mismatch"))
        );
        assert_eq!(
            verify_group_proof(&KEY, ob.root, ob.piece_len + 1, 2, bytes, &proof),
            Err(CoreCryptoError::AuthenticationFailed)
        );
        let mut wrong_root = ob.root;
        wrong_root.0[0] ^= 1;
        assert_eq!(
            verify_group_proof(&KEY, wrong_root, ob.piece_len, 2, bytes, &proof),
            Err(CoreCryptoError::AuthenticationFailed)
        );
        assert!(verify_group_proof(&KEY, ob.root, 1_048_577, 2, bytes, &proof).is_err());
        assert!(compute_piece_outboard(&KEY, &vec![0u8; PIECE_SIZE + 1]).is_err());
    }

    #[test]
    fn empty_piece_has_a_root_distinct_from_a_zero_byte_and_verifies() {
        let empty = compute_piece_outboard(&KEY, b"").unwrap();
        let zero = compute_piece_outboard(&KEY, &[0u8]).unwrap();
        assert_ne!(empty.root, zero.root);
        assert_eq!(empty.group_count(), 1);
        let proof = empty.proof_for_group(0).unwrap();
        assert!(proof.sibling_hashes.is_empty());
        verify_group_proof(&KEY, empty.root, 0, 0, b"", &proof).unwrap();
        assert!(verify_group_proof(&KEY, empty.root, 0, 0, &[0u8], &proof).is_err());
        assert!(verify_group_proof(&KEY, empty.root, 0, 1, b"", &proof).is_err());
    }

    #[test]
    fn a_trailing_zero_extension_changes_the_root() {
        // Two pieces with identical group hashes cannot exist, but two pieces whose
        // last group differs only by trailing zeros must still differ at the root.
        let a = compute_piece_outboard(&KEY, &piece(16_385)).unwrap();
        let mut longer = piece(16_385);
        longer.push(0);
        let b = compute_piece_outboard(&KEY, &longer).unwrap();
        assert_ne!(a.root, b.root);
    }

    #[test]
    fn packed_and_unpacked() {
        for len in [1usize, 16_384, 16_385, 100_000, 1_048_576] {
            let data = piece(len);
            let tree = compute_piece_outboard(&KEY, &data).unwrap();
            let groups = tree.group_count() as u16;
            for first in (0..groups).step_by(4) {
                let n = 4.min(groups - first);
                let p = pack(&data, &tree, first, n);
                let got = unpack(&KEY, &tree.root.0, len as u32, first, &p).unwrap();
                assert_eq!(got.len(), n as usize);
                for (g, b) in &got { assert_eq!(*b, group_of(&data, *g as usize)) }
                // In the wrong place, cut short, with something added, or with any bit changed: nothing.
                if groups > 4 { assert!(unpack(&KEY, &tree.root.0, len as u32, first ^ 1, &p).is_none()) }
                assert!(unpack(&KEY, &tree.root.0, len as u32, first, &p[..p.len() - 1]).is_none());
                assert!(unpack(&KEY, &tree.root.0, len as u32, first, &[&p[..], &[0]].concat()).is_none());
                for at in [0, p.len() / 2, p.len() - 1] { let mut q = p.clone(); q[at] ^= 4; assert!(unpack(&KEY, &tree.root.0, len as u32, first, &q).is_none()) }
            }
            assert!(unpack(&KEY, &tree.root.0, len as u32, 0, &[]).is_none());
        }
    }
}
