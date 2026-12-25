//! Encryption of stored credentials.
//!
//! Credentials are encrypted with XChaCha20-Poly1305 under a 32-byte key. The key
//! comes from `IRONPIPE_KEY` or from a `0600` key file created on first start. Each
//! ciphertext is bound to its credential ID through the AEAD associated data, so
//! moving a ciphertext to another row makes decryption fail.
//!
//! A key check value is stored in the settings table so the server refuses to start
//! with a key that does not match the database.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use base64::Engine as _;
use chacha20poly1305::{
    Key, XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use ironpipe_core::{
    Credential, CredentialError, CredentialId, CredentialResolver, Secret, async_trait,
    store::{EncryptedBlob, Store, StoreError},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

/// Setting key holding the key check value.
const KEY_CHECK_SETTING: &str = "secrets_key_check";
/// Associated data of the key check value.
const KEY_CHECK_AAD: &[u8] = b"ironpipe.key-check.v1";
/// Plaintext protected by the key check value.
const KEY_CHECK_PLAINTEXT: &[u8] = b"ironpipe key check v1";
/// Length of an XChaCha20-Poly1305 nonce.
const NONCE_LEN: usize = 24;
/// Length of the encryption key.
const KEY_LEN: usize = 32;

/// Where the encryption key comes from.
#[derive(Debug, Clone)]
enum KeySource {
    Env,
    File(PathBuf),
}

/// A failure of key management or credential encryption.
#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    /// A key or directory file operation failed.
    #[error("could not access {path}: {source}")]
    Io {
        /// The path involved.
        path: PathBuf,
        /// Why it failed.
        #[source]
        source: std::io::Error,
    },
    /// `IRONPIPE_KEY` is not a 32-byte key.
    #[error("IRONPIPE_KEY is not valid: {message}")]
    InvalidEnvKey {
        /// What is wrong, without echoing the key.
        message: String,
    },
    /// The key file does not hold a 32-byte key.
    #[error("the key file at {path} is not valid: {message}")]
    InvalidKeyFile {
        /// The key file.
        path: PathBuf,
        /// What is wrong, without echoing the key.
        message: String,
    },
    /// The key file is readable by other users.
    #[error(
        "the key file at {path} is readable by other users (mode {mode:#o}); run chmod 600 on it"
    )]
    UnsafeKeyFile {
        /// The key file.
        path: PathBuf,
        /// Its current permission bits.
        mode: u32,
    },
    /// The database was encrypted with a key that is not available.
    #[error(
        "the database is encrypted with a key that is not available; set IRONPIPE_KEY or restore the key file at {path}"
    )]
    KeyMissing {
        /// Where the key file is expected.
        path: PathBuf,
    },
    /// The key does not decrypt the stored key check.
    #[error(
        "the encryption key does not match this database; use the key the data was created with in IRONPIPE_KEY or restore the key file at {path}"
    )]
    KeyMismatch {
        /// Where the key file is expected.
        path: PathBuf,
    },
    /// Rotation needs a key file.
    #[error(
        "the encryption key comes from IRONPIPE_KEY, so it cannot be rotated here; use a key file instead"
    )]
    RotationNeedsFile,
    /// Reading or writing the store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Decryption or authentication failed.
    #[error("the credential could not be decrypted; check the encryption key")]
    Decrypt,
    /// Encryption failed.
    #[error("the credential could not be encrypted")]
    Encrypt,
}

/// Encrypts and decrypts stored credentials and resolves them for steps.
pub struct SecretService {
    store: Arc<dyn Store>,
    key: RwLock<Zeroizing<[u8; KEY_LEN]>>,
    source: KeySource,
}

impl std::fmt::Debug for SecretService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretService")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl SecretService {
    /// Opens the encryption key and checks it against the database.
    ///
    /// When `env_key` is `Some`, it must be a 32-byte key as 64 hexadecimal digits or
    /// base64, and it takes precedence over the key file. Otherwise the key file in
    /// `data_dir` is read, or created with `0600` permissions on first start.
    ///
    /// # Errors
    ///
    /// Returns [`SecretsError::KeyMissing`] or [`SecretsError::KeyMismatch`] when the
    /// database was created with another key, and an I/O or parse error when the key
    /// cannot be read or created.
    pub async fn open(
        store: Arc<dyn Store>,
        data_dir: &Path,
        env_key: Option<String>,
    ) -> Result<Self, SecretsError> {
        let key_path = data_dir.join(crate::config::KEY_FILE_NAME);

        let (source, existing) = match env_key {
            Some(raw) => (KeySource::Env, Some(parse_key_source(&raw, None)?)),
            None => match key_path.exists() {
                true => (
                    KeySource::File(key_path.clone()),
                    Some(read_key_file(&key_path)?),
                ),
                false => (KeySource::File(key_path.clone()), None),
            },
        };

        let check_setting = store.get_setting(KEY_CHECK_SETTING).await?;
        let key = match check_setting {
            Some(value) => {
                let stored = check_string(&value).ok_or_else(|| SecretsError::KeyMismatch {
                    path: key_path.clone(),
                })?;
                let found = existing.ok_or_else(|| SecretsError::KeyMissing {
                    path: key_path.clone(),
                })?;
                if !check_value_matches(&found, &stored) {
                    return Err(SecretsError::KeyMismatch { path: key_path });
                }
                found
            }
            None => match existing {
                Some(key) => {
                    write_key_check(&*store, &key).await?;
                    key
                }
                None => {
                    // A fresh database with no key anywhere: create the key file.
                    ensure_private_dir(data_dir).map_err(|source| SecretsError::Io {
                        path: data_dir.to_path_buf(),
                        source,
                    })?;
                    let generated = generate_key();
                    let key = create_key_file_exclusive(&key_path, &generated)?;
                    write_key_check(&*store, &key).await?;
                    key
                }
            },
        };

        Ok(Self {
            store,
            key: RwLock::new(Zeroizing::new(key)),
            source,
        })
    }

    /// Encrypts credential fields, binding the ciphertext to `id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the fields cannot be serialized or encrypted.
    pub fn encrypt_fields(
        &self,
        id: CredentialId,
        fields: &BTreeMap<String, String>,
    ) -> Result<EncryptedBlob, SecretsError> {
        let key = self.current_key();
        encrypt_fields_with(&key, id, fields)
    }

    /// Decrypts credential fields, checking that they belong to `id`.
    ///
    /// # Errors
    ///
    /// Returns [`SecretsError::Decrypt`] if the value was changed, encrypted under
    /// another key, or moved from another credential.
    pub fn decrypt_fields(
        &self,
        id: CredentialId,
        blob: &EncryptedBlob,
    ) -> Result<BTreeMap<String, Secret>, SecretsError> {
        let key = self.current_key();
        decrypt_fields_with(&key, id, blob)
    }

    /// Generates a new key, re-encrypts every credential and the key check, and
    /// replaces the key file. Returns how many credentials were rotated.
    ///
    /// Run rotation while no credential writes are in flight: the store has no
    /// transaction spanning credentials, settings, and the key file.
    ///
    /// # Errors
    ///
    /// Returns [`SecretsError::RotationNeedsFile`] when the key comes from
    /// `IRONPIPE_KEY`, and a store or I/O error if a step fails.
    pub async fn rotate(&self) -> Result<usize, SecretsError> {
        let KeySource::File(path) = &self.source else {
            return Err(SecretsError::RotationNeedsFile);
        };
        let old_key = self.current_key();
        let new_key = generate_key();

        let mut replacements = Vec::new();
        let mut count = 0;
        for meta in self.store.list_credentials().await? {
            let stored = self
                .store
                .get_credential(meta.id)
                .await?
                .ok_or_else(|| StoreError::not_found("credential", meta.id))?;
            let mut plain = decrypt_with(&old_key, &credential_aad(meta.id), &stored.blob)?;
            let blob = encrypt_with(&new_key, &credential_aad(meta.id), &plain);
            plain.zeroize();
            replacements.push((meta.id, blob?));
            count += 1;
        }

        let check = encode_key_check(&new_key)?;
        self.store.replace_blobs(replacements).await?;
        self.store
            .set_settings(BTreeMap::from([(
                KEY_CHECK_SETTING.to_owned(),
                Value::String(check),
            )]))
            .await?;
        write_key_file_replace(path, &new_key)?;
        *self.key.write().unwrap_or_else(PoisonError::into_inner) = Zeroizing::new(new_key);
        Ok(count)
    }

    fn current_key(&self) -> Zeroizing<[u8; KEY_LEN]> {
        self.key
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl CredentialResolver for SecretService {
    async fn get(&self, id: &str) -> Result<Credential, CredentialError> {
        let parsed: CredentialId = id
            .parse()
            .map_err(|_| CredentialError::NotFound(id.to_owned()))?;
        let stored = self
            .store
            .get_credential(parsed)
            .await
            .map_err(|error| CredentialError::Unavailable(error.to_string()))?
            .ok_or_else(|| CredentialError::NotFound(id.to_owned()))?;
        let fields = self
            .decrypt_fields(parsed, &stored.blob)
            .map_err(|_| CredentialError::Decrypt)?;
        Ok(Credential {
            id: parsed,
            name: stored.meta.name,
            credential_type: stored.meta.credential_type,
            fields,
        })
    }
}

fn generate_key() -> [u8; KEY_LEN] {
    rand::random()
}

fn credential_aad(id: CredentialId) -> Vec<u8> {
    format!("ironpipe.credential.v1:{id}").into_bytes()
}

fn encrypt_fields_with(
    key: &[u8; KEY_LEN],
    id: CredentialId,
    fields: &BTreeMap<String, String>,
) -> Result<EncryptedBlob, SecretsError> {
    let mut plaintext = serde_json::to_vec(fields).map_err(|_| SecretsError::Encrypt)?;
    let result = encrypt_with(key, &credential_aad(id), &plaintext);
    plaintext.zeroize();
    result
}

fn decrypt_fields_with(
    key: &[u8; KEY_LEN],
    id: CredentialId,
    blob: &EncryptedBlob,
) -> Result<BTreeMap<String, Secret>, SecretsError> {
    let mut plaintext = decrypt_with(key, &credential_aad(id), blob)?;
    let parsed: Result<BTreeMap<String, String>, _> = serde_json::from_slice(&plaintext);
    plaintext.zeroize();
    let fields = parsed.map_err(|_| SecretsError::Decrypt)?;
    Ok(fields
        .into_iter()
        .map(|(name, value)| (name, Secret::new(value)))
        .collect())
}

fn encrypt_with(
    key: &[u8; KEY_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<EncryptedBlob, SecretsError> {
    let key = Key::try_from(&key[..]).map_err(|_| SecretsError::Encrypt)?;
    let cipher = XChaCha20Poly1305::new(&key);
    let nonce: [u8; NONCE_LEN] = rand::random();
    let nonce_ref = XNonce::try_from(&nonce[..]).map_err(|_| SecretsError::Encrypt)?;
    let ciphertext = cipher
        .encrypt(
            &nonce_ref,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| SecretsError::Encrypt)?;
    Ok(EncryptedBlob {
        nonce: nonce.to_vec(),
        ciphertext,
    })
}

fn decrypt_with(
    key: &[u8; KEY_LEN],
    aad: &[u8],
    blob: &EncryptedBlob,
) -> Result<Vec<u8>, SecretsError> {
    if blob.nonce.len() != NONCE_LEN {
        return Err(SecretsError::Decrypt);
    }
    let key = Key::try_from(&key[..]).map_err(|_| SecretsError::Decrypt)?;
    let cipher = XChaCha20Poly1305::new(&key);
    let nonce = XNonce::try_from(&blob.nonce[..]).map_err(|_| SecretsError::Decrypt)?;
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: &blob.ciphertext,
                aad,
            },
        )
        .map_err(|_| SecretsError::Decrypt)
}

fn check_string(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn encode_key_check(key: &[u8; KEY_LEN]) -> Result<String, SecretsError> {
    let blob = encrypt_with(key, KEY_CHECK_AAD, KEY_CHECK_PLAINTEXT)?;
    Ok(format!(
        "{}:{}",
        hex::encode(&blob.nonce),
        hex::encode(&blob.ciphertext)
    ))
}

fn check_value_matches(key: &[u8; KEY_LEN], value: &str) -> bool {
    let Some((nonce_hex, cipher_hex)) = value.split_once(':') else {
        return false;
    };
    let (Ok(nonce), Ok(ciphertext)) = (hex::decode(nonce_hex), hex::decode(cipher_hex)) else {
        return false;
    };
    let blob = EncryptedBlob { nonce, ciphertext };
    let Ok(plaintext) = decrypt_with(key, KEY_CHECK_AAD, &blob) else {
        return false;
    };
    let matches = plaintext.as_slice().ct_eq(KEY_CHECK_PLAINTEXT).into();
    let mut plaintext = plaintext;
    plaintext.zeroize();
    matches
}

async fn write_key_check(store: &dyn Store, key: &[u8; KEY_LEN]) -> Result<(), SecretsError> {
    let check = encode_key_check(key)?;
    store
        .set_settings(BTreeMap::from([(
            KEY_CHECK_SETTING.to_owned(),
            Value::String(check),
        )]))
        .await?;
    Ok(())
}

fn parse_key_source(raw: &str, path: Option<&Path>) -> Result<[u8; KEY_LEN], SecretsError> {
    let trimmed = raw.trim();
    let error = |message: &str| match path {
        Some(path) => SecretsError::InvalidKeyFile {
            path: path.to_path_buf(),
            message: message.to_owned(),
        },
        None => SecretsError::InvalidEnvKey {
            message: message.to_owned(),
        },
    };
    if trimmed.is_empty() {
        return Err(error("it is empty"));
    }
    if trimmed.len() == KEY_LEN * 2 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let bytes = hex::decode(trimmed).map_err(|_| error("it is not hexadecimal"))?;
        return bytes
            .try_into()
            .map_err(|_| error("it is not 32 bytes long"));
    }
    let engines = [
        base64::engine::general_purpose::STANDARD,
        base64::engine::general_purpose::STANDARD_NO_PAD,
        base64::engine::general_purpose::URL_SAFE,
        base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ];
    for engine in engines {
        if let Ok(bytes) = engine.decode(trimmed)
            && bytes.len() == KEY_LEN
        {
            return bytes
                .try_into()
                .map_err(|_| error("it is not 32 bytes long"));
        }
    }
    Err(error(
        "use 64 hexadecimal digits or base64 for a 32-byte key",
    ))
}

fn read_key_file(path: &Path) -> Result<[u8; KEY_LEN], SecretsError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| SecretsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(SecretsError::InvalidKeyFile {
            path: path.to_path_buf(),
            message: "it is not a regular file".to_owned(),
        });
    }
    check_private_key_file(path, &metadata)?;
    let text = std::fs::read_to_string(path).map_err(|source| SecretsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    parse_key_source(&text, Some(path))
}

#[cfg(unix)]
fn check_private_key_file(path: &Path, metadata: &std::fs::Metadata) -> Result<(), SecretsError> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(SecretsError::UnsafeKeyFile {
            path: path.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_private_key_file(_path: &Path, _metadata: &std::fs::Metadata) -> Result<(), SecretsError> {
    Ok(())
}

/// Creates `dir` if needed and restricts it to its owner on Unix.
pub(crate) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Creates an empty file with owner-only permissions on Unix.
pub(crate) fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Restricts an existing file to its owner on Unix.
pub(crate) fn restrict_file(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

fn create_temp_key_file(dir: &Path) -> Result<(PathBuf, std::fs::File), SecretsError> {
    for _ in 0..8 {
        let suffix: [u8; 6] = rand::random();
        let path = dir.join(format!(".key-{}.tmp", hex::encode(suffix)));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(SecretsError::Io {
                    path: path.clone(),
                    source,
                });
            }
        }
    }
    Err(SecretsError::Io {
        path: dir.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not create a temporary key file",
        ),
    })
}

fn write_temp_key(
    path: &Path,
    file: &mut std::fs::File,
    key: &[u8; KEY_LEN],
) -> Result<(), SecretsError> {
    let io_error = |source: std::io::Error| SecretsError::Io {
        path: path.to_path_buf(),
        source,
    };
    let text = format!("{}\n", hex::encode(key));
    file.write_all(text.as_bytes()).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    Ok(())
}

/// Creates the key file only if it does not exist; otherwise reads the existing one.
fn create_key_file_exclusive(
    path: &Path,
    key: &[u8; KEY_LEN],
) -> Result<[u8; KEY_LEN], SecretsError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let (temp_path, mut file) = create_temp_key_file(dir)?;
    if let Err(error) = write_temp_key(&temp_path, &mut file, key) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    drop(file);
    let result = std::fs::hard_link(&temp_path, path);
    let _ = std::fs::remove_file(&temp_path);
    match result {
        Ok(()) => {
            restrict_file(path).map_err(|source| SecretsError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            Ok(*key)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read_key_file(path),
        Err(source) => Err(SecretsError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn write_key_file_replace(path: &Path, key: &[u8; KEY_LEN]) -> Result<(), SecretsError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let (temp_path, mut file) = create_temp_key_file(dir)?;
    if let Err(error) = write_temp_key(&temp_path, &mut file, key) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    drop(file);
    if let Err(source) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(SecretsError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    restrict_file(path).map_err(|source| SecretsError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// SHA-256 of a session or API token, used as the stored lookup value.
pub(crate) fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_parse_from_hex_and_base64_and_reject_other_input() {
        let bytes: [u8; 32] = [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
            25, 26, 27, 28, 29, 30, 31, 32,
        ];
        let hex_text = hex::encode(bytes);
        assert_eq!(parse_key_source(&hex_text, None).unwrap(), bytes);

        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        assert_eq!(parse_key_source(&b64, None).unwrap(), bytes);
        let url = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        assert_eq!(parse_key_source(&url, None).unwrap(), bytes);

        assert!(parse_key_source("", None).is_err());
        assert!(parse_key_source("abcd", None).is_err());
        let short = base64::engine::general_purpose::STANDARD.encode([1u8; 16]);
        assert!(parse_key_source(&short, None).is_err());
    }

    #[test]
    fn ciphertext_is_bound_to_the_credential_id() {
        let key: [u8; 32] = rand::random();
        let id_a = CredentialId::new();
        let id_b = CredentialId::new();
        let fields = BTreeMap::from([("token".to_owned(), "secret".to_owned())]);
        let blob = encrypt_fields_with(&key, id_a, &fields).unwrap();
        assert!(decrypt_fields_with(&key, id_a, &blob).is_ok());
        assert!(matches!(
            decrypt_fields_with(&key, id_b, &blob),
            Err(SecretsError::Decrypt)
        ));
        let wrong_key: [u8; 32] = rand::random();
        assert!(matches!(
            decrypt_fields_with(&wrong_key, id_a, &blob),
            Err(SecretsError::Decrypt)
        ));
    }

    #[test]
    fn key_check_detects_another_key() {
        let key: [u8; 32] = rand::random();
        let other: [u8; 32] = rand::random();
        let encoded = encode_key_check(&key).unwrap();
        assert!(check_value_matches(&key, &encoded));
        assert!(!check_value_matches(&other, &encoded));
        assert!(!check_value_matches(&key, "not-a-check"));
    }
}
