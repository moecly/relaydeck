use std::num::NonZeroU32;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use relaydeck_protocol::{ApiError, BackupBundle, EncryptedBackupBundle};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};

const BACKUP_VERSION: u32 = 2;
const KDF_NAME: &str = "pbkdf2-hmac-sha256";
const AAD: &[u8] = b"relaydeck-backup-v2";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const MIN_ITERATIONS: u32 = 10_000;
const MAX_ITERATIONS: u32 = 2_000_000;

pub(crate) fn encrypt_bundle(
    bundle: &BackupBundle,
    passphrase: &str,
    iterations: u32,
) -> Result<EncryptedBackupBundle, ApiError> {
    if passphrase.trim().is_empty() {
        return Err(ApiError::bad_request(
            "WebDAV backup passphrase must not be empty",
        ));
    }
    let iterations = iterations.clamp(MIN_ITERATIONS, MAX_ITERATIONS);
    let plaintext = serde_json::to_vec(bundle)
        .map_err(|error| ApiError::internal(format!("cannot encode backup: {error}")))?;
    let random = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    random
        .fill(&mut salt)
        .map_err(|_| ApiError::internal("cannot generate backup salt"))?;
    let mut nonce = [0u8; NONCE_LEN];
    random
        .fill(&mut nonce)
        .map_err(|_| ApiError::internal("cannot generate backup nonce"))?;
    let key = derive_key(passphrase, &salt, iterations)?;
    let mut ciphertext = plaintext;
    let key = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &key)
            .map_err(|_| ApiError::internal("cannot initialize backup cipher"))?,
    );
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(AAD),
        &mut ciphertext,
    )
    .map_err(|_| ApiError::internal("cannot encrypt backup"))?;
    Ok(EncryptedBackupBundle {
        version: BACKUP_VERSION,
        encrypted: true,
        kdf: KDF_NAME.to_string(),
        iterations,
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(ciphertext),
    })
}

pub(crate) fn decrypt_bundle(
    envelope: &EncryptedBackupBundle,
    passphrase: &str,
) -> Result<BackupBundle, ApiError> {
    if !envelope.encrypted || envelope.version != BACKUP_VERSION {
        return Err(ApiError::bad_request("unsupported encrypted backup format"));
    }
    if envelope.kdf != KDF_NAME {
        return Err(ApiError::bad_request(format!(
            "unsupported backup KDF: {}",
            envelope.kdf
        )));
    }
    if passphrase.trim().is_empty() {
        return Err(ApiError::bad_request(
            "WebDAV backup passphrase is required",
        ));
    }
    let salt = STANDARD
        .decode(&envelope.salt)
        .map_err(|_| ApiError::bad_request("backup salt is not valid base64"))?;
    let nonce = STANDARD
        .decode(&envelope.nonce)
        .map_err(|_| ApiError::bad_request("backup nonce is not valid base64"))?;
    if salt.len() != SALT_LEN || nonce.len() != NONCE_LEN {
        return Err(ApiError::bad_request(
            "backup salt or nonce has invalid length",
        ));
    }
    let mut ciphertext = STANDARD
        .decode(&envelope.ciphertext)
        .map_err(|_| ApiError::bad_request("backup ciphertext is not valid base64"))?;
    let key = derive_key(passphrase, &salt, envelope.iterations)?;
    let key = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &key)
            .map_err(|_| ApiError::internal("cannot initialize backup cipher"))?,
    );
    let nonce: [u8; NONCE_LEN] = nonce
        .try_into()
        .map_err(|_| ApiError::bad_request("backup nonce has invalid length"))?;
    let plaintext = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(AAD),
            &mut ciphertext,
        )
        .map_err(|_| ApiError::bad_request("backup passphrase is wrong or data is corrupted"))?;
    serde_json::from_slice(plaintext)
        .map_err(|error| ApiError::bad_request(format!("invalid backup payload: {error}")))
}

fn derive_key(passphrase: &str, salt: &[u8], iterations: u32) -> Result<[u8; 32], ApiError> {
    let iterations = iterations.clamp(MIN_ITERATIONS, MAX_ITERATIONS);
    let iterations = NonZeroU32::new(iterations)
        .ok_or_else(|| ApiError::bad_request("backup KDF iterations must be positive"))?;
    let mut key = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        salt,
        passphrase.as_bytes(),
        &mut key,
    );
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn sample_bundle() -> BackupBundle {
        BackupBundle {
            version: 1,
            created_at: chrono::Utc::now(),
            config: relaydeck_protocol::AppConfig::default(),
            profiles: BTreeMap::from([("default.yaml".to_string(), "mixed-port: 7890".into())]),
        }
    }

    #[test]
    fn encrypts_and_decrypts_bundle() {
        let bundle = sample_bundle();
        let envelope = encrypt_bundle(&bundle, "correct horse", 100_000).expect("encrypt");
        assert!(envelope.encrypted);
        assert_ne!(envelope.ciphertext, "");
        let restored = decrypt_bundle(&envelope, "correct horse").expect("decrypt");
        assert_eq!(restored.profiles, bundle.profiles);
        assert_eq!(
            restored.config.core.api_secret,
            bundle.config.core.api_secret
        );
    }

    #[test]
    fn rejects_wrong_passphrase_and_tampering() {
        let bundle = sample_bundle();
        let mut envelope = encrypt_bundle(&bundle, "correct horse", 100_000).expect("encrypt");
        assert!(decrypt_bundle(&envelope, "wrong").is_err());
        let mut ciphertext = STANDARD.decode(&envelope.ciphertext).expect("base64");
        ciphertext[0] ^= 0x01;
        envelope.ciphertext = STANDARD.encode(ciphertext);
        assert!(decrypt_bundle(&envelope, "correct horse").is_err());
    }

    #[test]
    fn refuses_empty_passphrase() {
        assert!(encrypt_bundle(&sample_bundle(), "", 100_000).is_err());
    }
}
