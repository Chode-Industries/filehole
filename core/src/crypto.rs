//! The few things the room itself needs: who somebody is, and messages only they can read.
//!
//! Everyone gets new keys for each room, Ed25519 to sign and X25519 to agree on a key with each of the others. The room's own key, which only
//! those with the link have, goes into every one of those as well. So recording it all now and breaking X25519 with a quantum computer later
//! isn't enough without the link. The connections themselves have ML-KEM-768 on top (quic.rs).
use aws_lc_rs::agreement::{agree, PrivateKey, UnparsedPublicKey, X25519};
use aws_lc_rs::signature::{self, Ed25519KeyPair, KeyPair};
use zeroize::{Zeroize, Zeroizing};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::Aes256Gcm;
use base64::engine::{general_purpose::GeneralPurpose, DecodePaddingMode, GeneralPurposeConfig};
use base64::{alphabet, Engine};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

const ANY: GeneralPurposeConfig = GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true);
const PLAIN: GeneralPurpose = GeneralPurpose::new(&alphabet::STANDARD, ANY);
const URL: GeneralPurpose = GeneralPurpose::new(&alphabet::URL_SAFE, ANY.with_encode_padding(false));

pub fn b64(u: &[u8]) -> String { PLAIN.encode(u) }
pub fn b64url(u: &[u8]) -> String { URL.encode(u) }
/// Either kind, with or without padding, as the pages take it.
pub fn unb64(s: &str) -> Option<Vec<u8>> {
    if s.contains(['-', '_']) { URL.decode(s.replace('+', "-").replace('/', "_")).ok() } else { PLAIN.decode(s).ok() }
}

/// The system's own randomness. Without it nothing here would be safe, so there's no way on.
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("no randomness");
    b
}
/// Page ids, and anything else that needs a name nobody can guess.
pub fn new_id() -> String { b64url(&random::<9>()) }

/// The name of a room on a relay, from its host's key: knowing the name doesn't let anyone else have it.
pub fn room_id(token: &[u8]) -> String { b64url(&sha256(&[b"file hole room|", token].concat())[..16]) }
pub fn sha256(data: &[u8]) -> [u8; 32] { Sha256::digest(data).into() }
pub fn hmac(key: &[u8], text: &str) -> [u8; 32] {
    let mut h = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("any length works");
    h.update(text.as_bytes());
    h.finalize().into_bytes().into()
}
/// The same time whatever the bytes are.
pub fn same(a: &[u8], b: &[u8]) -> bool { subtle::ConstantTimeEq::ct_eq(a, b).into() }

/// Overwrites a secret string's buffer in place and clears it.
pub fn wipe_str(s: &mut String) { s.zeroize() }

/// An AES-256-GCM key. Sealed things are iv[12] + ciphertext + tag.
pub struct Sealer(Aes256Gcm);
impl Sealer {
    pub fn new(secret: &[u8], salt: &[u8], info: &str) -> Sealer {
        let mut key = [0; 32];
        hkdf::Hkdf::<Sha256>::new(Some(salt), secret).expand(info.as_bytes(), &mut key).expect("32 bytes is fine");
        let s = Sealer(Aes256Gcm::new(&key.into()));
        key.zeroize();
        s
    }
    pub fn seal(&self, text: &[u8], aad: &str) -> Vec<u8> {
        let iv = random::<12>();
        let mut out = iv.to_vec();
        out.extend(self.0.encrypt(&iv.into(), Payload { msg: text, aad: aad.as_bytes() }).expect("never that long"));
        out
    }
    pub fn open(&self, sealed: &[u8], aad: &str) -> Option<Vec<u8>> {
        let (iv, text) = sealed.split_first_chunk::<12>()?;
        self.0.decrypt(iv.into(), Payload { msg: text, aad: aad.as_bytes() }).ok()
    }
}

/// What someone is known by in one room: `sign` proves it's them, `seal` lets others write to them alone.
pub struct Keys { sign: Ed25519KeyPair, seal: PrivateKey, pub public: Public }

/// The public halves, as they travel: b64 of 32 bytes each.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Public { pub sign: String, pub seal: String }

fn key(s: &str) -> Option<[u8; 32]> { if s.len() > 44 { return None } unb64(s)?.try_into().ok().filter(|k| *k != [0; 32]) }

impl Default for Keys { fn default() -> Keys { Keys::new() } }
impl Keys {
    pub fn new() -> Keys { Keys::from(&Zeroizing::new(random()), &Zeroizing::new(random())) }
    fn from(sign: &[u8; 32], seal: &[u8; 32]) -> Keys {
        let sign = Ed25519KeyPair::from_seed_unchecked(sign).expect("32 bytes is right");
        let seal = PrivateKey::from_private_key(&X25519, seal).expect("32 bytes is right");
        let public = Public { sign: b64(sign.public_key().as_ref()), seal: b64(seal.compute_public_key().expect("it has one").as_ref()) };
        Keys { sign, seal, public }
    }
    pub fn sign(&self, kind: &str, text: &str) -> String { b64(self.sign.sign(format!("{kind}|{text}").as_bytes()).as_ref()) }
    /// A key only the two of them can work out. None if theirs isn't a real one.
    pub fn pair(&self, theirs: &str, room: &[u8], ids: [&str; 2]) -> Option<Sealer> {
        let far = key(theirs)?;
        fn sort<'a>(a: [&'a str; 2]) -> [&'a str; 2] { if a[0] < a[1] { a } else { [a[1], a[0]] } }
        let ([a, b], far_text) = (sort(ids), b64(&far));
        let [x, y] = sort([&self.public.seal, &far_text]);
        // It refuses keys that would give everyone the same answer.
        agree(&self.seal, UnparsedPublicKey::new(&X25519, far), (), |s| Ok(Sealer::new(s, room, &format!("pair 3|{a}|{b}|{x}|{y}")))).ok()
    }
}

pub struct Checker([u8; 32]);
impl Checker {
    pub fn new(public: &str) -> Option<Checker> { Some(Checker(key(public)?)) }
    pub fn ok(&self, kind: &str, text: &str, sig: &str) -> bool {
        let Some(s) = unb64(sig) else { return false };
        signature::UnparsedPublicKey::new(&signature::ED25519, self.0).verify(format!("{kind}|{text}").as_bytes(), &s).is_ok()
    }
}
/// Is it something that could be a key?
pub fn good_key(s: &str) -> bool { key(s).is_some() }

/// The words a guest reads out to the host. Both sides work them out for themselves.
/// Each adds a random number, and the guest is bound to its own (`promise`) before it sees the host's. So someone in
/// between can't keep trying keys until both screens show the same words: they get one guess in 94 million.
pub fn check_code(host_pub: &str, guest_pub: &str, host_id: &str, guest_id: &str, host_nonce: &str, guest_nonce: &str) -> String {
    let u = sha256(["check", host_pub, guest_pub, host_id, guest_id, host_nonce, guest_nonce].join("|").as_bytes());
    let two = |i: usize| u16::from_be_bytes([u[i], u[i + 1]]) as usize;
    format!("{} {} {}", crate::words::word(two(0)), crate::words::word(two(2)), 10 + u32::from_be_bytes([u[4], u[5], u[6], u[7]]) % 90)
}

pub fn nonce() -> String { b64url(&random::<16>()) }
/// What a guest promises before the host shows its number.
pub fn promise(nonce: &str, public: &str, id: &str) -> String { b64(&sha256(["promise", nonce, public, id].join("|").as_bytes())) }
/// Which host this is, for the end of a link. 16 bytes: nobody can make a key with the same one.
pub fn print_of(public: &str) -> String { b64url(&sha256(format!("host|{public}").as_bytes())[..16]) }

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> { (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect() }

    #[test]
    fn known_answers() {
        // RFC 7748, 6.1.
        let a = Keys::from(&[1; 32], &hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a").try_into().unwrap());
        assert_eq!(a.public.seal, b64(&hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")));
        // RFC 8032, 7.1, test 1.
        let k = Keys::from(&hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60").try_into().unwrap(), &[1; 32]);
        assert_eq!(k.public.sign, b64(&hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")));
        // RFC 4231, test 2.
        assert_eq!(hmac(b"Jefe", "what do ya want for nothing?").to_vec(), hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
    }

    #[test]
    fn keys_work_and_nonsense_doesnt() {
        let (a, b) = (Keys::new(), Keys::new());
        assert!(Checker::new(&a.public.sign).unwrap().ok("x", "llama", &a.sign("x", "llama")));
        assert!(!Checker::new(&b.public.sign).unwrap().ok("x", "llama", &a.sign("x", "llama")));
        let (x, y) = (a.pair(&b.public.seal, b"k", ["1", "2"]).unwrap(), b.pair(&a.public.seal, b"k", ["2", "1"]).unwrap());
        let mut s = x.seal(b"llama", "aad");
        assert_eq!(y.open(&s, "aad").unwrap(), b"llama");
        assert!(y.open(&s, "").is_none());
        s[14] ^= 1;
        assert!(y.open(&s, "aad").is_none() && y.open(&s[..11], "aad").is_none() && y.open(&[], "").is_none());
        for bad in ["", "AAAA", "llama!", &b64(&[4; 33]), &b64(&[0; 32])] { assert!(!good_key(bad) && a.pair(bad, b"", ["1", "2"]).is_none()) }
        // Keys everyone gets the same answer from.
        for weak in [[1].into_iter().chain([0; 31]).collect::<Vec<u8>>(), [0xec].into_iter().chain([0xff; 30]).chain([0x7f]).collect()] { assert!(a.pair(&b64(&weak), b"", ["1", "2"]).is_none()) }
        assert_eq!(unb64("-_-_"), unb64("+/+/"));
        assert_eq!(unb64("QQ"), unb64("QQ=="));
        assert!(same(b"ab", b"ab") && !same(b"ab", b"ac") && !same(b"a", b"ab"));
    }
}
