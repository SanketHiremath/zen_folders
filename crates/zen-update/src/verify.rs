use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// SHA-256 of a file.
pub fn digest_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Parses a base64 public key (blank/invalid ⇒ None).
pub fn public_key_from_text(s: &str) -> Option<VerifyingKey> {
    let bytes = B64.decode(s.trim()).ok()?;
    let arr: [u8; 32] = bytes.try_into().ok()?;
    VerifyingKey::from_bytes(&arr).ok()
}

/// Checks `file` against its published SHA-256 (`sha256_text`, first token, hex) and Ed25519
/// signature (`sig_text`, base64) over the SHA-256 digest.
pub fn verify(file: &Path, sha256_text: &str, sig_text: &str, key: &VerifyingKey) -> Result<(), crate::UpdateError> {
    let digest = digest_file(file)?;
    let published = sha256_text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    if published != hex(&digest) {
        return Err(crate::UpdateError::Verification);
    }
    let sig_bytes = B64.decode(sig_text.trim()).map_err(|_| crate::UpdateError::Verification)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| crate::UpdateError::Verification)?;
    key.verify_strict(&digest, &sig).map_err(|_| crate::UpdateError::Verification)
}

/// Generates a signing key. Returns (private key base64, public key base64).
pub fn keygen() -> Result<(String, String), crate::UpdateError> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| crate::UpdateError::Io(std::io::Error::other(e.to_string())))?;
    let sk = SigningKey::from_bytes(&seed);
    Ok((B64.encode(sk.to_bytes()), B64.encode(sk.verifying_key().to_bytes())))
}

/// Signs the SHA-256 digest of `file` with a base64 private key; returns the base64 signature.
pub fn sign_file(file: &Path, private_b64: &str) -> Result<String, crate::UpdateError> {
    let bytes = B64.decode(private_b64.trim()).map_err(|_| crate::UpdateError::Verification)?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| crate::UpdateError::Verification)?;
    let sk = SigningKey::from_bytes(&arr);
    Ok(B64.encode(sk.sign(&digest_file(file)?).to_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_verify_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("ZenFolders-1.1.0.dmg");
        std::fs::write(&f, vec![42u8; 100_000]).unwrap();
        let (sk, pk) = keygen().unwrap();
        let key = public_key_from_text(&pk).unwrap();
        let sig = sign_file(&f, &sk).unwrap();
        let sha = format!("{}  ZenFolders-1.1.0.dmg\n", hex(&digest_file(&f).unwrap()));
        verify(&f, &sha, &sig, &key).unwrap();

        // Tampered file.
        std::fs::write(&f, vec![43u8; 100_000]).unwrap();
        assert!(matches!(verify(&f, &sha, &sig, &key), Err(crate::UpdateError::Verification)));
        // Correct checksum for the tampered file, but the signature doesn't match it.
        let sha2 = hex(&digest_file(&f).unwrap());
        assert!(matches!(verify(&f, &sha2, &sig, &key), Err(crate::UpdateError::Verification)));
        // Wrong key.
        let (_, other) = keygen().unwrap();
        let sig2 = sign_file(&f, &sk).unwrap();
        assert!(verify(&f, &sha2, &sig2, &key).is_ok());
        assert!(verify(&f, &sha2, &sig2, &public_key_from_text(&other).unwrap()).is_err());
        // Missing / garbage signature.
        assert!(verify(&f, &sha2, "", &key).is_err());
        assert!(verify(&f, &sha2, "not base64!", &key).is_err());
    }

    #[test]
    fn public_key_parsing() {
        assert!(public_key_from_text("").is_none());
        assert!(public_key_from_text("   \n").is_none());
        assert!(public_key_from_text("abc").is_none());
        let (_, pk) = keygen().unwrap();
        assert!(public_key_from_text(&format!("{pk}\n")).is_some());
    }
}
