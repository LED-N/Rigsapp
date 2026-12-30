//! The manifests of a release: what its files are, with their sizes and hashes. Up to 0.1.2 they
//! were signed, and the versions before 0.1.2 accept nothing else. Since then their signature is
//! empty: what is trusted is where they come from, Rigsapp's releases on GitHub over HTTPS. One
//! that is there is still checked: it tells a release of then from a copy handed out before.
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;

/// The keys that signed the releases up to 0.1.2, one a line.
const PUBLISHERS: &str = include_str!("publisher.pub");
pub const MAX_DOCUMENT: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Purpose {
    Setup,
    Channel,
    Catalog,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document<T> {
    format: u8,
    purpose: Purpose,
    content: T,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed {
    payload: String,
    /// Empty: not signed.
    signature: String,
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(result, "{b:02x}").expect("writing to a string");
    }
    result
}

fn decode<const N: usize>(s: &str) -> Result<[u8; N], String> {
    if s.len() != N * 2 || !s.is_ascii() {
        return Err("invalid signature encoding".into());
    }
    let mut bytes = [0; N];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| "invalid hex")?;
    }
    if hex(&bytes) != s {
        return Err("non-canonical encoding".into());
    }
    Ok(bytes)
}

pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub fn read_bounded(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > max as u64 {
        return Err(io::Error::other("file too large"));
    }
    file.take(max.saturating_add(1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(io::Error::other("file too large"));
    }
    Ok(bytes)
}

/// How to sign; `None`: without a signature, as every release after 0.1.2.
pub type Sign<'a> = Option<&'a dyn Fn(&[u8]) -> [u8; 64]>;

pub fn seal<T: Serialize>(purpose: Purpose, content: &T, sign: Sign<'_>) -> Result<Vec<u8>, String> {
    let payload = serde_json::to_string(&Document {
        format: 1,
        purpose,
        content,
    })
    .map_err(|e| e.to_string())?;
    let signature = sign.map_or_else(String::new, |sign| hex(&sign(payload.as_bytes())));
    let bytes = serde_json::to_vec(&Signed { payload, signature }).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_DOCUMENT {
        return Err("manifest is too large".into());
    }
    Ok(bytes)
}

fn keys(list: &str) -> impl Iterator<Item = &str> {
    list.lines().map(str::trim).filter(|key| !key.is_empty())
}

/// Whether the versions before 0.1.2 accept what this key signs.
pub fn is_publisher(public: &str) -> bool {
    keys(PUBLISHERS).any(|key| key == public)
}

/// Whether a document has a signature that the versions before 0.1.2 accept.
pub fn is_signed(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Signed>(bytes).is_ok_and(|doc| check_signature(&doc, PUBLISHERS).is_ok())
}

pub fn open<T: DeserializeOwned>(bytes: &[u8], purpose: Purpose) -> Result<T, String> {
    verify(bytes, purpose, PUBLISHERS)
}

/// `accepted`: the keys, one a line.
fn verify<T: DeserializeOwned>(bytes: &[u8], purpose: Purpose, accepted: &str) -> Result<T, String> {
    if bytes.len() > MAX_DOCUMENT {
        return Err("document is too large".into());
    }
    let doc: Signed = serde_json::from_slice(bytes).map_err(|_| "invalid document")?;
    if !doc.signature.is_empty() {
        check_signature(&doc, accepted)?;
    }
    let content: Document<T> = serde_json::from_str(&doc.payload).map_err(|_| "invalid payload")?;
    if content.purpose != purpose || content.format != 1 {
        return Err("wrong artifact type or version".into());
    }
    Ok(content.content)
}

fn check_signature(doc: &Signed, accepted: &str) -> Result<(), String> {
    let publishers = keys(accepted)
        .map(|key| VerifyingKey::from_bytes(&decode(key)?).map_err(|_| "invalid publisher".to_owned()))
        .collect::<Result<Vec<_>, String>>()?;
    let signature = Signature::from_bytes(&decode(&doc.signature)?);
    if !publishers
        .iter()
        .any(|public| public.verify_strict(doc.payload.as_bytes(), &signature).is_ok())
    {
        return Err("untrusted signature".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn a_document_without_signature_is_read_as_what_it_says_it_is() {
        let plain = seal(Purpose::Channel, &"1.0.0", None).unwrap();
        assert_eq!(open::<String>(&plain, Purpose::Channel).unwrap(), "1.0.0");
        assert!(open::<String>(&plain, Purpose::Setup).is_err());
        assert!(!is_signed(&plain) && !is_signed(b"{}"));
    }

    #[test]
    fn a_signature_that_is_there_must_be_of_a_known_key() {
        let k = SigningKey::from_bytes(&[1; 32]);
        let key = hex(k.verifying_key().as_bytes());
        let signed = seal(Purpose::Catalog, &"model", Some(&|b| k.sign(b).to_bytes())).unwrap();
        assert_eq!(verify::<String>(&signed, Purpose::Catalog, &key).unwrap(), "model");
        assert!(verify::<String>(&signed, Purpose::Channel, &key).is_err());
        assert!(open::<String>(&signed, Purpose::Catalog).is_err());
        let altered = String::from_utf8(signed).unwrap().replace("model", "other");
        assert!(verify::<String>(altered.as_bytes(), Purpose::Catalog, &key).is_err());
        assert!(verify::<String>(&vec![0; MAX_DOCUMENT + 1], Purpose::Setup, &key).is_err());
    }

    #[test]
    fn the_spare_key_signs_too_and_no_other() {
        let [first, spare, other] = [1, 2, 3].map(|seed| SigningKey::from_bytes(&[seed; 32]));
        let public = |key: &SigningKey| hex(key.verifying_key().as_bytes());
        let both = format!("{}\n{}\n", public(&first), public(&spare));
        let sign = |key: &SigningKey| seal(Purpose::Setup, &1, Some(&|b| key.sign(b).to_bytes())).unwrap();
        for key in [&first, &spare] {
            assert_eq!(verify::<u8>(&sign(key), Purpose::Setup, &both), Ok(1));
        }
        assert!(verify::<u8>(&sign(&other), Purpose::Setup, &both).is_err());
        assert!(verify::<u8>(&sign(&first), Purpose::Setup, "").is_err());
        // Those of this application can be read.
        assert!(keys(PUBLISHERS).next().is_some());
        for key in keys(PUBLISHERS) {
            assert!(VerifyingKey::from_bytes(&decode(key).unwrap()).is_ok());
            assert!(is_publisher(key));
        }
        assert!(!is_publisher(&public(&other)));
    }
}
