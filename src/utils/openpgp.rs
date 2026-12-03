//! Just enough OpenPGP (RFC 4880) to check the one kind of signature
//! Rustloader relies on: a binary, version 4 RSA signature over a file, made
//! by a key the build pins. Anything else is refused. ring does the RSA.
//!
//! Used for yt-dlp's `SHA2-256SUMS.sig`: an engine update's checksums are
//! trusted only once their signature verifies with yt-dlp's published key
//! (`assets/keys/`, docs/engineering/next-generation/UPDATE_FLOW.md).

use ring::digest;
use ring::signature::{
    RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_2048_8192_SHA512,
};

/// An RSA public key from a version 4 OpenPGP key packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RsaKey {
    n: Vec<u8>,
    e: Vec<u8>,
    /// The v4 fingerprint: SHA-1 over the key packet (RFC 4880 §12.2).
    fingerprint: [u8; 20],
}

impl RsaKey {
    /// The key in the first packet of a binary (not ASCII-armored) key.
    pub fn from_packets(data: &[u8]) -> Result<Self, String> {
        let (tag, body, _) = packet(data)?;
        if tag != 6 {
            return Err("not a public key".to_string());
        }
        Self::from_key_body(body)
    }

    fn from_key_body(body: &[u8]) -> Result<Self, String> {
        // Version 4, creation time (4 bytes), algorithm 1 (RSA), MPIs n and e.
        if body.len() < 6 || body[0] != 4 {
            return Err("not a version 4 key".to_string());
        }
        if body[5] != 1 {
            return Err("not an RSA key".to_string());
        }
        let (n, rest) = mpi(&body[6..])?;
        let (e, _) = mpi(rest)?;
        let len = u16::try_from(body.len()).map_err(|_| "key too large".to_string())?;
        let mut hashed = vec![0x99];
        hashed.extend_from_slice(&len.to_be_bytes());
        hashed.extend_from_slice(body);
        let mut fingerprint = [0u8; 20];
        fingerprint
            .copy_from_slice(digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, &hashed).as_ref());
        Ok(Self {
            n: n.to_vec(),
            e: e.to_vec(),
            fingerprint,
        })
    }

    /// The fingerprint in upper-case hex, as OpenPGP tools print it.
    pub fn fingerprint_hex(&self) -> String {
        self.fingerprint
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect()
    }
}

/// Check that `signature` (one binary signature packet) is `key`'s signature
/// of `data`.
pub fn verify(key: &RsaKey, data: &[u8], signature: &[u8]) -> Result<(), String> {
    let (tag, body, rest) = packet(signature)?;
    if tag != 2 || !rest.is_empty() {
        return Err("not a single signature".to_string());
    }
    if body.len() < 6 || body[0] != 4 {
        return Err("not a version 4 signature".to_string());
    }
    if body[1] != 0x00 {
        return Err("not a signature of a binary file".to_string());
    }
    if body[2] != 1 {
        return Err("not an RSA signature".to_string());
    }
    let params = match body[3] {
        8 => &RSA_PKCS1_2048_8192_SHA256,
        10 => &RSA_PKCS1_2048_8192_SHA512,
        _ => return Err("an unsupported hash".to_string()),
    };

    let hashed_end = 6 + usize::from(u16::from_be_bytes([body[4], body[5]]));
    let hashed = body.get(6..hashed_end).ok_or(TRUNCATED)?;
    let unhashed_len = body.get(hashed_end..hashed_end + 2).ok_or(TRUNCATED)?;
    let unhashed_end =
        hashed_end + 2 + usize::from(u16::from_be_bytes([unhashed_len[0], unhashed_len[1]]));
    let unhashed = body.get(hashed_end + 2..unhashed_end).ok_or(TRUNCATED)?;
    let left16 = body.get(unhashed_end..unhashed_end + 2).ok_or(TRUNCATED)?;
    let (value, rest) = mpi(&body[unhashed_end + 2..])?;
    if !rest.is_empty() {
        return Err("unexpected data after the signature".to_string());
    }

    // Made by the pinned key: every issuer named must be it, and one must be.
    let mut issued_by_key = false;
    for (critical, kind, content) in subpackets(hashed)? {
        match kind {
            2 => {}
            33 => {
                if content.len() != 21 || content[0] != 4 || content[1..] != key.fingerprint {
                    return Err("made by another key".to_string());
                }
                issued_by_key = true;
            }
            16 => {
                if content != &key.fingerprint[12..] {
                    return Err("made by another key".to_string());
                }
                issued_by_key = true;
            }
            _ if critical => return Err("an unsupported signature property".to_string()),
            _ => {}
        }
    }
    for (_, kind, content) in subpackets(unhashed)? {
        // Unhashed data isn't covered by the signature: it may only agree.
        if kind == 16 && content != &key.fingerprint[12..] {
            return Err("made by another key".to_string());
        }
    }
    if !issued_by_key {
        return Err("names no signing key".to_string());
    }

    // The signed message: the data, the hashed part of the packet, then the
    // v4 trailer (RFC 4880 §5.2.4).
    let mut message = Vec::with_capacity(data.len() + hashed_end + 6);
    message.extend_from_slice(data);
    message.extend_from_slice(&body[..hashed_end]);
    message.extend_from_slice(&[4, 0xFF]);
    message.extend_from_slice(&(hashed_end as u32).to_be_bytes());
    let algorithm = if body[3] == 8 {
        &digest::SHA256
    } else {
        &digest::SHA512
    };
    if digest::digest(algorithm, &message).as_ref()[..2] != *left16 {
        return Err("doesn't match the file".to_string());
    }
    // ring wants the signature as long as the modulus.
    if value.len() > key.n.len() {
        return Err("doesn't match the key".to_string());
    }
    let mut padded = vec![0u8; key.n.len() - value.len()];
    padded.extend_from_slice(value);
    RsaPublicKeyComponents {
        n: &key.n,
        e: &key.e,
    }
    .verify(params, &message, &padded)
    .map_err(|_| "doesn't match the file".to_string())
}

const TRUNCATED: &str = "the signature is incomplete";

/// One packet: (tag, body, what follows). Old and new header formats;
/// indeterminate and partial lengths are refused.
fn packet(data: &[u8]) -> Result<(u8, &[u8], &[u8]), String> {
    let first = *data.first().ok_or(TRUNCATED)?;
    if first & 0x80 == 0 {
        return Err("not OpenPGP data".to_string());
    }
    let (tag, header, len) = if first & 0x40 == 0 {
        let tag = (first >> 2) & 0x0F;
        let width = match first & 3 {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => return Err("an indeterminate length".to_string()),
        };
        let bytes = data.get(1..1 + width).ok_or(TRUNCATED)?;
        let len = bytes.iter().fold(0usize, |n, b| (n << 8) | usize::from(*b));
        (tag, 1 + width, len)
    } else {
        let tag = first & 0x3F;
        let o1 = usize::from(*data.get(1).ok_or(TRUNCATED)?);
        match o1 {
            0..=191 => (tag, 2, o1),
            192..=223 => {
                let o2 = usize::from(*data.get(2).ok_or(TRUNCATED)?);
                (tag, 3, ((o1 - 192) << 8) + o2 + 192)
            }
            255 => {
                let bytes = data.get(2..6).ok_or(TRUNCATED)?;
                (
                    tag,
                    6,
                    bytes.iter().fold(0usize, |n, b| (n << 8) | usize::from(*b)),
                )
            }
            _ => return Err("a partial length".to_string()),
        }
    };
    let body = data.get(header..header + len).ok_or(TRUNCATED)?;
    Ok((tag, body, &data[header + len..]))
}

/// A multiprecision integer: (big-endian bytes without leading zeros, rest).
fn mpi(data: &[u8]) -> Result<(&[u8], &[u8]), String> {
    let bits = data.get(..2).ok_or(TRUNCATED)?;
    let bits = usize::from(u16::from_be_bytes([bits[0], bits[1]]));
    let len = bits.div_ceil(8);
    let value = data.get(2..2 + len).ok_or(TRUNCATED)?;
    if value.first().is_none_or(|b| *b == 0) {
        return Err("a malformed number".to_string());
    }
    Ok((value, &data[2 + len..]))
}

/// A signature subpacket: (critical, type, content).
type Subpacket<'a> = (bool, u8, &'a [u8]);

/// Signature subpackets, in order.
fn subpackets(mut data: &[u8]) -> Result<Vec<Subpacket<'_>>, String> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let o1 = usize::from(data[0]);
        let (header, len) = match o1 {
            0..=191 => (1, o1),
            192..=254 => {
                let o2 = usize::from(*data.get(1).ok_or(TRUNCATED)?);
                (2, ((o1 - 192) << 8) + o2 + 192)
            }
            _ => {
                let bytes = data.get(1..5).ok_or(TRUNCATED)?;
                (
                    5,
                    bytes.iter().fold(0usize, |n, b| (n << 8) | usize::from(*b)),
                )
            }
        };
        let sub = data.get(header..header + len).ok_or(TRUNCATED)?;
        let (&kind, content) = sub.split_first().ok_or(TRUNCATED)?;
        out.push((kind & 0x80 != 0, kind & 0x7F, content));
        data = &data[header + len..];
    }
    Ok(out)
}

/// A throwaway key that signs like yt-dlp does, for tests that serve
/// releases locally. Never used outside tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA512};

    fn pair() -> RsaKeyPair {
        RsaKeyPair::from_der(include_bytes!("testdata/openpgp-test-rsa2048.der")).expect("test key")
    }

    fn encode_mpi(value: &[u8]) -> Vec<u8> {
        let value: Vec<u8> = value.iter().copied().skip_while(|b| *b == 0).collect();
        let bits = value.len() * 8 - value[0].leading_zeros() as usize;
        let mut out = (bits as u16).to_be_bytes().to_vec();
        out.extend(value);
        out
    }

    pub(crate) fn key() -> RsaKey {
        let public = ring::signature::RsaPublicKeyComponents::<Vec<u8>>::from(pair().public());
        let mut body = vec![4, 0x65, 0, 0, 0, 1];
        body.extend(encode_mpi(&public.n));
        body.extend(encode_mpi(&public.e));
        RsaKey::from_key_body(&body).expect("test key")
    }

    /// A binary v4 SHA-512 signature of `data`, as yt-dlp publishes them.
    pub(crate) fn sign(data: &[u8]) -> Vec<u8> {
        let key = key();
        let mut subpackets = vec![22, 33, 4];
        subpackets.extend(key.fingerprint);
        subpackets.extend([5, 2, 0x6B, 0x04, 0xD1, 0x00]);
        let mut hashed = vec![4, 0x00, 1, 10, 0, subpackets.len() as u8];
        hashed.extend(&subpackets);
        let mut message = data.to_vec();
        message.extend(&hashed);
        message.extend([4, 0xFF]);
        message.extend((hashed.len() as u32).to_be_bytes());
        let pair = pair();
        let mut value = vec![0u8; pair.public().modulus_len()];
        pair.sign(
            &RSA_PKCS1_SHA512,
            &SystemRandom::new(),
            &message,
            &mut value,
        )
        .expect("sign");
        let mut body = hashed;
        body.extend([0, 0]);
        body.extend(&digest::digest(&digest::SHA512, &message).as_ref()[..2]);
        body.extend(encode_mpi(&value));
        let mut packet = vec![0x89];
        packet.extend((body.len() as u16).to_be_bytes());
        packet.extend(body);
        packet
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUMS: &[u8] = include_bytes!("testdata/yt-dlp-2026.11.23-SHA2-256SUMS");
    const SIG: &[u8] = include_bytes!("testdata/yt-dlp-2026.11.23-SHA2-256SUMS.sig");

    fn yt_dlp() -> RsaKey {
        RsaKey::from_packets(include_bytes!("../../assets/keys/yt-dlp.gpg")).expect("yt-dlp key")
    }

    #[test]
    fn yt_dlps_real_signature_verifies_with_its_published_key() {
        let key = yt_dlp();
        assert_eq!(
            key.fingerprint_hex(),
            "AC0CBBE6848D6A873464AF4E57CF65933B5A7581"
        );
        verify(&key, SUMS, SIG).expect("yt-dlp 2026.11.23's SHA2-256SUMS.sig");
    }

    #[test]
    fn a_changed_file_or_signature_is_refused() {
        let key = yt_dlp();
        let mut sums = SUMS.to_vec();
        sums[0] ^= 1;
        assert!(verify(&key, &sums, SIG).is_err(), "changed checksums");
        let mut sig = SIG.to_vec();
        let last = sig.len() - 1;
        sig[last] ^= 1;
        assert!(verify(&key, SUMS, &sig).is_err(), "changed signature");
        // Every truncation is refused, never a panic.
        for end in 0..SIG.len() {
            assert!(verify(&key, SUMS, &SIG[..end]).is_err(), "cut at {end}");
        }
        let mut longer = SIG.to_vec();
        longer.push(0);
        assert!(verify(&key, SUMS, &longer).is_err(), "trailing data");
    }

    #[test]
    fn another_keys_signature_is_refused_both_ways() {
        assert!(
            verify(&testing::key(), SUMS, SIG).is_err(),
            "yt-dlp's signature, test key"
        );
        let ours = testing::sign(SUMS);
        verify(&testing::key(), SUMS, &ours).expect("the test key verifies its own");
        assert!(
            verify(&yt_dlp(), SUMS, &ours).is_err(),
            "test signature, yt-dlp key"
        );
    }

    #[test]
    fn armored_and_unknown_input_is_refused() {
        let key = yt_dlp();
        assert!(verify(&key, SUMS, b"-----BEGIN PGP SIGNATURE-----").is_err());
        assert!(verify(&key, SUMS, b"").is_err());
        assert!(
            RsaKey::from_packets(SIG).is_err(),
            "a signature is not a key"
        );
    }
}
