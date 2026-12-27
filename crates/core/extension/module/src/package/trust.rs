use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The detached signature file carried by a module source tree.
pub const MODULE_SIGNATURE_FILE: &str = "module.sig";
/// A bundle signature attests to the complete distribution, including member sidecars.
pub const BUNDLE_SIGNATURE_FILE: &str = "bundle.sig";

/// The provenance tier assigned to an installed module.
///
/// The ordering is intentional: a policy minimum accepts that tier and every
/// stronger tier. `Verified` is reserved for records carrying a signature
/// that a configured trusted key verifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustTier {
    Core,
    Verified,
    Community,
    Local,
}

impl Default for TrustTier {
    fn default() -> Self {
        Self::Local
    }
}

/// Module-id scope reserved for modules shipped with MESH. Package installs
/// cannot claim it, so an unlocked module in this scope came with the
/// distribution rather than from a git or path source.
pub const CORE_SCOPE: &str = "@mesh/";

/// Reject an installed source that claims the reserved core scope.
pub fn check_installable_module_id(module_id: &str) -> Result<(), String> {
    if module_id.starts_with(CORE_SCOPE) {
        Err(format!(
            "module id {module_id} uses the reserved {CORE_SCOPE} scope, which only modules \
             shipped with MESH may use; rename the module to install it from this source"
        ))
    } else {
        Ok(())
    }
}

impl TrustTier {
    /// Tier for a module in the module tree with no lock record. Only
    /// distribution-shipped modules are Core; see [`CORE_SCOPE`].
    pub fn for_unlocked_module(module_id: &str) -> Self {
        if module_id.starts_with(CORE_SCOPE) {
            Self::Core
        } else {
            Self::Local
        }
    }

    /// Tier for an unsigned installed source. Installed sources are never
    /// Core, whatever their module id.
    pub fn for_source(is_git: bool) -> Self {
        if is_git { Self::Community } else { Self::Local }
    }

    pub fn requires_signature(self) -> bool {
        matches!(self, Self::Verified)
    }
}

/// A detached signature record carried with lock provenance and `module.sig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignedProvenance {
    pub key_id: String,
    pub algorithm: String,
    /// Standard base64 encoded raw signature bytes.
    pub signature: String,
}

impl SignedProvenance {
    pub fn validate(&self) -> Result<(), String> {
        if self.key_id.trim().is_empty() {
            return Err("signed provenance keyId cannot be empty".into());
        }
        if self.algorithm.trim().is_empty() {
            return Err("signed provenance algorithm cannot be empty".into());
        }
        if self.signature.trim().is_empty() {
            return Err("signed provenance signature cannot be empty".into());
        }
        if decode_base64(&self.signature).is_err() {
            return Err("signed provenance signature must be standard base64".into());
        }
        Ok(())
    }
}

/// A public verification key trusted by the root graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustedKey {
    pub algorithm: String,
    /// PEM encoded public key accepted by the configured verification backend.
    pub public_key: String,
}

impl TrustedKey {
    fn validate(&self, key_id: &str) -> Result<(), String> {
        if key_id.trim().is_empty() {
            return Err("trust key id cannot be empty".into());
        }
        if self.algorithm.trim().is_empty() {
            return Err(format!("trust key {key_id} algorithm cannot be empty"));
        }
        if self.public_key.trim().is_empty() {
            return Err(format!("trust key {key_id} publicKey cannot be empty"));
        }
        Ok(())
    }
}

/// User policy for which provenance tiers may enter the active graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrustPolicy {
    #[serde(default)]
    pub minimum: TrustTier,
    /// User-controlled trust anchors. A signature never elevates a module
    /// unless its key id resolves in this map.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, TrustedKey>,
}

impl Default for TrustPolicy {
    fn default() -> Self {
        Self {
            minimum: TrustTier::Local,
            keys: BTreeMap::new(),
        }
    }
}

impl TrustPolicy {
    pub fn allows(&self, tier: TrustTier) -> bool {
        tier <= self.minimum
    }

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        for (key_id, key) in &self.keys {
            key.validate(key_id)?;
        }
        Ok(())
    }

    /// Validate one source candidate before it is placed in the live module
    /// tree or admitted to an activation transaction.
    pub fn validate_candidate(
        &self,
        module_id: &str,
        version: &str,
        digest: &str,
        tier: TrustTier,
        signature: Option<&SignedProvenance>,
    ) -> Result<(), String> {
        let assessment = self.assess(module_id, version, digest, tier, signature);
        if !assessment.signature_valid {
            return Err(assessment
                .error
                .unwrap_or_else(|| "provenance signature verification failed".into()));
        }
        if !self.allows(tier) {
            return Err(format!(
                "module {module_id} has {tier:?} provenance, below the configured {:?} trust minimum",
                self.minimum
            ));
        }
        Ok(())
    }

    /// Assess the complete provenance record before graph activation.
    pub(crate) fn assess(
        &self,
        module_id: &str,
        version: &str,
        digest: &str,
        tier: TrustTier,
        signature: Option<&SignedProvenance>,
    ) -> TrustAssessment {
        let Some(signature) = signature else {
            return if tier.requires_signature() {
                TrustAssessment::rejected(
                    tier,
                    "verified provenance requires a detached signature".into(),
                )
            } else {
                TrustAssessment::accepted(tier)
            };
        };

        let Some(key) = self.keys.get(&signature.key_id) else {
            return TrustAssessment::rejected(
                tier,
                format!(
                    "signature key {} is not trusted by the root graph",
                    signature.key_id
                ),
            );
        };
        if !signature.algorithm.eq_ignore_ascii_case(&key.algorithm) {
            return TrustAssessment::rejected(
                tier,
                format!(
                    "signature algorithm {} does not match trusted key {}",
                    signature.algorithm, key.algorithm
                ),
            );
        }

        let payload = signed_provenance_payload(module_id, version, digest);
        let result = match signature.algorithm.to_ascii_lowercase().as_str() {
            "ed25519" => verify_ed25519(&key.public_key, &payload, &signature.signature),
            algorithm => Err(format!("unsupported signature algorithm {algorithm}")),
        };
        match result {
            Ok(()) => TrustAssessment::accepted(tier),
            Err(error) => TrustAssessment::rejected(tier, error),
        }
    }
}

/// The stable bytes signed by a module publisher.
pub fn signed_provenance_payload(module_id: &str, version: &str, digest: &str) -> Vec<u8> {
    format!("mesh-provenance/v1\n{module_id}\n{version}\n{digest}\n").into_bytes()
}

/// Sign a module or bundle with an external Ed25519 PKCS#8 DER file. Writes only
/// the public detached signature and returns the PEM verification key.
pub fn sign_module(root: &Path, key_id: &str, key_path: &Path) -> Result<String, String> {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::os::unix::fs::MetadataExt;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let metadata = fs::symlink_metadata(key_path).map_err(|error| error.to_string())?;
    if !metadata.is_file()
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
        || metadata.len() > 4096
        || key_path
            .canonicalize()
            .map_err(|error| error.to_string())?
            .starts_with(&root)
    {
        return Err(
            "use a private, unlinked Ed25519 key file outside the module (mode 0600)".into(),
        );
    }
    super::validate_module_tree(&root).map_err(|error| error.to_string())?;
    let (sidecar, payload) = if let Some(bundle) =
        super::StagedBundle::read(&root).map_err(|error| error.to_string())?
    {
        (
            BUNDLE_SIGNATURE_FILE,
            signed_provenance_payload(&bundle.name, &bundle.locked.version, &bundle.locked.digest),
        )
    } else {
        let manifest = super::ModuleManifest::from_path(&root.join("module.json"))
            .map_err(|error| error.to_string())?;
        check_installable_module_id(&manifest.name)?;
        let digest = super::module_tree_digest(&root).map_err(|error| error.to_string())?;
        (
            MODULE_SIGNATURE_FILE,
            signed_provenance_payload(&manifest.name, &manifest.version, &digest),
        )
    };
    let mut der = fs::read(key_path).map_err(|error| error.to_string())?;
    let key = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&der);
    der.fill(0);
    let key = key.map_err(|_| "expected an Ed25519 PKCS#8 DER key")?;
    let record = SignedProvenance {
        key_id: key_id.to_string(),
        algorithm: "ed25519".into(),
        signature: encode_base64(key.sign(&payload).as_ref()),
    };
    record.validate()?;
    let public = [ED25519_SPKI_HEADER.as_slice(), key.public_key().as_ref()].concat();
    let pem = format!(
        "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----",
        encode_base64(&public)
    );
    verify_ed25519(&pem, &payload, &record.signature)?;
    let content = serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?;
    super::profile::atomic_write_unlocked(&root.join(sidecar), &content)
        .map_err(|error| error.to_string())?;
    Ok(pem)
}

/// Result of applying a root graph's trust policy to one module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrustAssessment {
    pub tier: TrustTier,
    pub signature_valid: bool,
    pub error: Option<String>,
}

impl TrustAssessment {
    pub(crate) fn accepted(tier: TrustTier) -> Self {
        Self {
            tier,
            signature_valid: true,
            error: None,
        }
    }

    pub(crate) fn rejected(tier: TrustTier, error: String) -> Self {
        Self {
            tier,
            signature_valid: false,
            error: Some(error),
        }
    }
}

/// Load an optional detached signature from a module directory.
pub fn load_module_signature(
    root: &Path,
) -> Result<Option<SignedProvenance>, super::ModuleManifestError> {
    load_signature(root, MODULE_SIGNATURE_FILE)
}

pub(super) fn load_signature(
    root: &Path,
    sidecar: &str,
) -> Result<Option<SignedProvenance>, super::ModuleManifestError> {
    let path = root.join(sidecar);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(super::ModuleManifestError::Io { path, source }),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(super::ModuleManifestError::Validation(format!(
            "{} must be a regular, non-symlink file",
            path.display()
        )));
    }
    super::validate_regular_file(&path, sidecar)?;
    let content = fs::read_to_string(&path).map_err(|source| super::ModuleManifestError::Io {
        path: path.clone(),
        source,
    })?;
    let signature = serde_json::from_str::<SignedProvenance>(&content).map_err(|source| {
        super::ModuleManifestError::Json {
            path: path.clone(),
            source,
        }
    })?;
    signature.validate().map_err(|message| {
        super::ModuleManifestError::Validation(format!(
            "{} has invalid detached provenance: {message}",
            path.display()
        ))
    })?;
    Ok(Some(signature))
}

fn verify_ed25519(public_key: &str, payload: &[u8], signature: &str) -> Result<(), String> {
    let signature = decode_base64(signature)?;
    if signature.len() != 64 {
        return Err(format!(
            "ed25519 signature has {} bytes; expected 64",
            signature.len()
        ));
    }
    let key = ed25519_key_from_pem(public_key)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(payload, &signature)
        .map_err(|_| "ed25519 signature verification failed".into())
}

/// DER header of an Ed25519 `SubjectPublicKeyInfo` (RFC 8410); the 32 key
/// bytes follow it.
const ED25519_SPKI_HEADER: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

fn ed25519_key_from_pem(pem: &str) -> Result<[u8; 32], String> {
    let body = pem
        .split_once("-----BEGIN PUBLIC KEY-----")
        .and_then(|(_, rest)| rest.split_once("-----END PUBLIC KEY-----"))
        .map(|(body, _)| body.split_ascii_whitespace().collect::<String>())
        .ok_or("trusted key is not a PEM encoded public key")?;
    decode_base64(&body)?
        .strip_prefix(&ED25519_SPKI_HEADER)
        .and_then(|key| key.try_into().ok())
        .ok_or_else(|| "trusted key is not an Ed25519 public key".into())
}

fn encode_base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    bytes
        .chunks(3)
        .flat_map(|chunk| {
            let word = (0..3).fold(0u32, |word, at| {
                word << 8 | u32::from(chunk.get(at).copied().unwrap_or(0))
            });
            (0..4).map(move |at| {
                if at > chunk.len() {
                    '='
                } else {
                    char::from(DIGITS[(word >> (18 - 6 * at)) as usize & 63])
                }
            })
        })
        .collect()
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return Err("base64 value has an invalid length".into());
    }
    let mut output = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks_exact(4) {
        let a = base64_value(chunk[0])?;
        let b = base64_value(chunk[1])?;
        let c = if chunk[2] == b'=' {
            0
        } else {
            base64_value(chunk[2])?
        };
        let d = if chunk[3] == b'=' {
            0
        } else {
            base64_value(chunk[3])?
        };
        if chunk[2] == b'=' && chunk[3] != b'=' {
            return Err("base64 padding is invalid".into());
        }
        if (chunk[2] == b'=' || chunk[3] == b'=') && chunk != &bytes[bytes.len() - 4..] {
            return Err("base64 padding must occur only at the end".into());
        }
        output.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            output.push((b << 4) | (c >> 2));
        }
        if chunk[3] != b'=' {
            output.push((c << 6) | d);
        }
    }
    Ok(output)
}

fn base64_value(value: u8) -> Result<u8, String> {
    match value {
        b'A'..=b'Z' => Ok(value - b'A'),
        b'a'..=b'z' => Ok(value - b'a' + 26),
        b'0'..=b'9' => Ok(value - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        b'=' => Err("unexpected base64 padding".into()),
        _ => Err("base64 value contains an invalid character".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publisher_and_installer_share_the_signed_tree_format() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mesh-sign-{}", std::process::id()));
        let root = dir.join("module");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("module.json"),
            r#"{"name":"@me/kit","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        )
        .unwrap();
        let private =
            ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                .unwrap();
        let key = dir.join("key.der");
        fs::write(&key, private.as_ref()).unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(sign_module(&root, "publisher", &key).is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        let public_key = sign_module(&root, "publisher", &key).unwrap();
        let signature = load_module_signature(&root).unwrap().unwrap();
        let policy = TrustPolicy {
            minimum: TrustTier::Verified,
            keys: BTreeMap::from([(
                "publisher".to_owned(),
                TrustedKey {
                    algorithm: "ed25519".into(),
                    public_key,
                },
            )]),
        };
        let verify = || {
            policy.validate_candidate(
                "@me/kit",
                "1.0.0",
                &super::super::module_tree_digest(&root).unwrap(),
                TrustTier::Verified,
                Some(&signature),
            )
        };
        verify().unwrap();
        fs::write(root.join("edited"), "changed").unwrap();
        assert!(verify().is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn minimum_trust_policy_accepts_only_the_requested_tier_or_stronger() {
        let policy = TrustPolicy {
            minimum: TrustTier::Verified,
            keys: BTreeMap::new(),
        };

        assert!(policy.allows(TrustTier::Core));
        assert!(policy.allows(TrustTier::Verified));
        assert!(!policy.allows(TrustTier::Community));
        assert!(!policy.allows(TrustTier::Local));
    }

    #[test]
    fn installed_sources_never_receive_the_core_tier() {
        assert_eq!(TrustTier::for_source(true), TrustTier::Community);
        assert_eq!(TrustTier::for_source(false), TrustTier::Local);
        assert!(check_installable_module_id("@mesh/navigation-bar").is_err());
        assert!(check_installable_module_id("@me/navigation-bar").is_ok());
    }

    #[test]
    fn verified_provenance_requires_a_signature_and_trusted_key() {
        let policy = TrustPolicy {
            minimum: TrustTier::Verified,
            keys: BTreeMap::new(),
        };
        let assessment = policy.assess(
            "@me/example",
            "1.0.0",
            "sha256:abc",
            TrustTier::Verified,
            None,
        );
        assert!(!assessment.signature_valid);
        assert!(assessment.error.unwrap().contains("requires"));
    }

    #[test]
    fn signed_payload_is_stable_and_framed() {
        assert_eq!(
            signed_provenance_payload("@me/example", "1.0.0", "sha256:abc"),
            b"mesh-provenance/v1\n@me/example\n1.0.0\nsha256:abc\n"
        );
    }

    const RELEASE_KEY: &str = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAEYEaRXq7W+vyZLw5SxnhZylZ349Kig7suzbL+cg5Lv4=\n-----END PUBLIC KEY-----\n";
    const OTHER_KEY: &str = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEA11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=\n-----END PUBLIC KEY-----\n";
    const RELEASE_SIGNATURE: &str =
        "4cmj4x5zOntkuyqeN+mocm4BAGpTSIfTa++tK7YFPAlMiHPM+/DrW2QOfQ5OmXArNLT9chbK36LjG885e5f9Cg==";

    fn assess_release(public_key: &str, signature: &str, version: &str) -> TrustAssessment {
        let policy = TrustPolicy {
            minimum: TrustTier::Verified,
            keys: BTreeMap::from([(
                "release".into(),
                TrustedKey {
                    algorithm: "ed25519".into(),
                    public_key: public_key.into(),
                },
            )]),
        };
        let signature = SignedProvenance {
            key_id: "release".into(),
            algorithm: "ed25519".into(),
            signature: signature.into(),
        };
        policy.assess(
            "@me/example",
            version,
            "sha256:abc",
            TrustTier::Verified,
            Some(&signature),
        )
    }

    #[test]
    fn configured_ed25519_key_accepts_the_matching_provenance_payload() {
        assert_eq!(
            assess_release(RELEASE_KEY, RELEASE_SIGNATURE, "1.0.0"),
            TrustAssessment::accepted(TrustTier::Verified)
        );
    }

    #[test]
    fn ed25519_verification_rejects_every_mismatch() {
        // The same signature with the group order added to its scalar: the
        // curve equation still holds, so only a strict verifier refuses it.
        let mut malleated = decode_base64(RELEASE_SIGNATURE).unwrap();
        let order: [u8; 32] = [
            0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9,
            0xde, 0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
        ];
        let mut carry = 0u16;
        for (byte, add) in malleated[32..].iter_mut().zip(order) {
            carry += u16::from(*byte) + u16::from(add);
            *byte = carry as u8;
            carry >>= 8;
        }
        let malleated = encode_base64(&malleated);
        let flipped = RELEASE_SIGNATURE.replacen('4', "5", 1);
        let truncated_key = RELEASE_KEY.replace("Lv4=", "");
        let x25519_key = RELEASE_KEY.replace("MCowBQYDK2Vw", "MCowBQYDK2Vu");
        for (case, key, signature, version) in [
            ("other version", RELEASE_KEY, RELEASE_SIGNATURE, "1.0.1"),
            ("other key", OTHER_KEY, RELEASE_SIGNATURE, "1.0.0"),
            ("altered signature", RELEASE_KEY, &flipped, "1.0.0"),
            ("malleated signature", RELEASE_KEY, &malleated, "1.0.0"),
            ("short signature", RELEASE_KEY, "4cmj", "1.0.0"),
            ("truncated key", &truncated_key, RELEASE_SIGNATURE, "1.0.0"),
            ("non-Ed25519 key", &x25519_key, RELEASE_SIGNATURE, "1.0.0"),
            (
                "bare base64 key",
                "MCowBQYDK2Vw",
                RELEASE_SIGNATURE,
                "1.0.0",
            ),
        ] {
            let assessment = assess_release(key, signature, version);
            assert!(!assessment.signature_valid, "{case}");
            assert!(assessment.error.is_some(), "{case}");
        }
    }

    #[test]
    #[ignore = "timing workload"]
    fn signature_verification_cost() {
        for _ in 0..3 {
            let start = std::time::Instant::now();
            for _ in 0..100 {
                assert!(assess_release(RELEASE_KEY, RELEASE_SIGNATURE, "1.0.0").signature_valid);
            }
            eprintln!("100 signed modules: {:?}", start.elapsed());
        }
    }

    #[test]
    fn signature_validation_rejects_non_base64() {
        let signature = SignedProvenance {
            key_id: "release".into(),
            algorithm: "ed25519".into(),
            signature: "not base64".into(),
        };
        assert!(signature.validate().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn module_signature_rejects_symlink_before_reading_provenance() {
        let root = std::env::temp_dir().join(format!("mesh-provenance-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let outside = root
            .parent()
            .unwrap()
            .join(format!("mesh-provenance-outside-{}", std::process::id()));
        fs::write(&outside, "not provenance").unwrap();
        std::os::unix::fs::symlink(&outside, root.join(MODULE_SIGNATURE_FILE)).unwrap();

        let error = load_module_signature(&root).unwrap_err();

        assert!(error.to_string().contains("symlink"));
        fs::remove_dir_all(root).unwrap();
        fs::remove_file(outside).unwrap();
    }
}
