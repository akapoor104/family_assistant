//! Web Push: VAPID (RFC 8292) and message encryption (RFC 8291, `aes128gcm`
//! content coding of RFC 8188), implemented over RustCrypto primitives.
//!
//! The application server key pair is generated once and kept in the
//! encrypted `secrets` table (name `notify.vapid`).

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use fa_core::Timestamp;
use fa_store::Store;
use hkdf::Hkdf;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::{PublicKey, SecretKey};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::send::{BoxFuture, PushRequest, PushSender, SendError};

/// Name of the stored VAPID private key.
const SECRET_NAME: &str = "notify.vapid";

/// Record size announced in the header (RFC 8291 section 4).
const RECORD_SIZE: u32 = 4096;

/// Largest plaintext that fits one record: the size minus the 86-byte
/// header's share, the delimiter and the tag. Payloads are far smaller.
pub const MAX_PAYLOAD: usize = 3993;

/// Why a message could not be encrypted.
#[derive(Debug, thiserror::Error)]
pub enum WebPushError {
    /// The subscription's public key or secret is not usable.
    #[error("invalid subscription key material")]
    BadKey,
    /// The payload is larger than one record.
    #[error("payload too large")]
    TooLarge,
    /// The system random source failed.
    #[error("random source failed")]
    Random,
    /// Stored VAPID key could not be read or written.
    #[error("vapid key: {0}")]
    Store(#[from] fa_store::StoreError),
}

/// The application server's key pair.
#[derive(Clone)]
pub struct Vapid {
    secret: SecretKey,
}

impl std::fmt::Debug for Vapid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vapid").finish_non_exhaustive()
    }
}

fn random_secret() -> Result<SecretKey, WebPushError> {
    // A random 32-byte string is a valid P-256 scalar with overwhelming
    // probability; try again in the vanishing case it is not.
    for _ in 0..8 {
        let mut bytes = Zeroizing::new([0u8; 32]);
        getrandom::fill(bytes.as_mut_slice()).map_err(|_| WebPushError::Random)?;
        if let Ok(key) = SecretKey::from_slice(bytes.as_slice()) {
            return Ok(key);
        }
    }
    Err(WebPushError::Random)
}

impl Vapid {
    /// Reads the stored key, or generates and stores one.
    pub async fn load_or_create(store: &Store, now: Timestamp) -> Result<Self, WebPushError> {
        if let Some(bytes) = store.secrets().get(SECRET_NAME).await? {
            if let Ok(secret) = SecretKey::from_slice(&bytes) {
                return Ok(Self { secret });
            }
            tracing::error!("stored VAPID key is unreadable; generating a new one");
        }
        let secret = random_secret()?;
        store
            .secrets()
            .put(SECRET_NAME, secret.to_bytes().as_slice(), now)
            .await?;
        Ok(Self { secret })
    }

    /// A key from raw bytes (tests).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WebPushError> {
        SecretKey::from_slice(bytes)
            .map(|secret| Self { secret })
            .map_err(|_| WebPushError::BadKey)
    }

    /// The public key, uncompressed, base64url: what the browser passes as
    /// `applicationServerKey`.
    #[must_use]
    pub fn public_key(&self) -> String {
        B64.encode(public_bytes(&self.secret.public_key()))
    }

    /// The `Authorization` header value for a push to `endpoint` (RFC 8292).
    pub fn authorization(
        &self,
        endpoint: &url::Url,
        subject: &str,
        now_unix: i64,
    ) -> Result<String, WebPushError> {
        let origin = endpoint.origin().ascii_serialization();
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = serde_json::json!({
            "aud": origin,
            "exp": now_unix + 12 * 3600,
            "sub": subject,
        });
        let claims = B64.encode(claims.to_string());
        let signing_input = format!("{header}.{claims}");
        let key = SigningKey::from(&self.secret);
        let signature: Signature = key.sign(signing_input.as_bytes());
        Ok(format!(
            "vapid t={signing_input}.{}, k={}",
            B64.encode(signature.to_bytes()),
            self.public_key()
        ))
    }
}

fn public_bytes(key: &PublicKey) -> Vec<u8> {
    use p256::elliptic_curve::sec1::ToSec1Point;
    key.to_sec1_point(false).as_bytes().to_vec()
}

/// Encrypts `payload` for a subscription (RFC 8291 section 3.4), with a
/// fresh sender key and salt. Returns the whole request body.
pub fn encrypt(payload: &[u8], ua_public: &[u8], auth: &[u8]) -> Result<Vec<u8>, WebPushError> {
    let sender = random_secret()?;
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| WebPushError::Random)?;
    encrypt_with(payload, ua_public, auth, &salt, &sender)
}

/// [`encrypt`] with the sender key and salt given, for the RFC test vector.
pub fn encrypt_with(
    payload: &[u8],
    ua_public: &[u8],
    auth: &[u8],
    salt: &[u8; 16],
    sender: &SecretKey,
) -> Result<Vec<u8>, WebPushError> {
    if payload.len() > MAX_PAYLOAD {
        return Err(WebPushError::TooLarge);
    }
    let ua = PublicKey::from_sec1_bytes(ua_public).map_err(|_| WebPushError::BadKey)?;
    if auth.len() != 16 {
        return Err(WebPushError::BadKey);
    }
    let as_public = public_bytes(&sender.public_key());
    let shared = p256::ecdh::diffie_hellman(sender.to_nonzero_scalar(), ua.as_affine());

    let mut key_info = b"WebPush: info\0".to_vec();
    key_info.extend_from_slice(ua_public);
    key_info.extend_from_slice(&as_public);
    let mut ikm = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes().as_slice())
        .expand(&key_info, ikm.as_mut_slice())
        .map_err(|_| WebPushError::BadKey)?;

    let prk = Hkdf::<Sha256>::new(Some(salt), ikm.as_slice());
    let mut cek = Zeroizing::new([0u8; 16]);
    prk.expand(b"Content-Encoding: aes128gcm\0", cek.as_mut_slice())
        .map_err(|_| WebPushError::BadKey)?;
    let mut nonce = [0u8; 12];
    prk.expand(b"Content-Encoding: nonce\0", &mut nonce)
        .map_err(|_| WebPushError::BadKey)?;

    let mut plain = payload.to_vec();
    plain.push(0x02);
    let cipher = Aes128Gcm::new_from_slice(cek.as_slice()).map_err(|_| WebPushError::BadKey)?;
    let sealed = cipher
        .encrypt(
            &Nonce::try_from(nonce.as_slice()).map_err(|_| WebPushError::BadKey)?,
            plain.as_slice(),
        )
        .map_err(|_| WebPushError::BadKey)?;

    let mut body = Vec::with_capacity(86 + sealed.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(u8::try_from(as_public.len()).map_err(|_| WebPushError::BadKey)?);
    body.extend_from_slice(&as_public);
    body.extend_from_slice(&sealed);
    Ok(body)
}

/// Sends push messages to the browsers' push services over HTTPS.
pub struct WebPushSender {
    vapid: Vapid,
    subject: String,
    http: reqwest::Client,
    clock: crate::Clock,
}

impl WebPushSender {
    /// `subject` is the contact in VAPID claims: a `mailto:` or `https:` URL.
    pub fn new(vapid: Vapid, subject: String, clock: crate::Clock) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(20))
            .user_agent("family-assistant")
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            vapid,
            subject,
            http,
            clock,
        })
    }
}

/// Push services browsers use: an exact name, or any name under a suffix
/// (matched on whole labels).
const PUSH_HOSTS: &[&str] = &["fcm.googleapis.com"];
const PUSH_SUFFIXES: &[&str] = &[
    "push.services.mozilla.com",
    "push.apple.com",
    "notify.windows.com",
];

fn known_push_host(host: &str) -> bool {
    PUSH_HOSTS.contains(&host)
        || PUSH_SUFFIXES.iter().any(|s| {
            host.strip_suffix(s)
                .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.'))
        })
}

/// An endpoint must be HTTPS to a known push service. An allow-list, because
/// a public name can resolve to a private address, so a registered
/// subscription cannot aim the server at the home network.
pub fn check_endpoint(endpoint: &str) -> Result<url::Url, &'static str> {
    let url = url::Url::parse(endpoint).map_err(|_| "endpoint is not a URL")?;
    if url.scheme() != "https" {
        return Err("endpoint must be https");
    }
    match url.host() {
        Some(url::Host::Domain(d)) if known_push_host(&d.to_ascii_lowercase()) => {}
        _ => return Err("endpoint host is not allowed"),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("endpoint must not carry credentials");
    }
    Ok(url)
}

impl PushSender for WebPushSender {
    fn send<'a>(&'a self, request: &'a PushRequest) -> BoxFuture<'a, Result<(), SendError>> {
        Box::pin(async move {
            let url = check_endpoint(&request.subscription.endpoint)
                .map_err(|e| SendError::permanent(e.to_owned()))?;
            let ua = B64
                .decode(&request.subscription.p256dh)
                .map_err(|_| SendError::permanent("bad subscription key"))?;
            let auth = B64
                .decode(&request.subscription.auth)
                .map_err(|_| SendError::permanent("bad subscription key"))?;
            let body = encrypt(&request.payload, &ua, &auth)
                .map_err(|e| SendError::permanent(e.to_string()))?;
            let now = (self.clock)().timestamp();
            let authorization = self
                .vapid
                .authorization(&url, &self.subject, now)
                .map_err(|e| SendError::permanent(e.to_string()))?;
            let response = self
                .http
                .post(url)
                .header("Authorization", authorization)
                .header("Content-Encoding", "aes128gcm")
                .header("Content-Type", "application/octet-stream")
                .header("TTL", request.ttl_seconds.to_string())
                .header("Urgency", request.urgency)
                .body(body)
                .send()
                .await
                .map_err(|e| {
                    SendError::retry(format!("push service unreachable: {}", e.without_url()))
                })?;
            let status = response.status();
            if status.is_success() {
                Ok(())
            } else if status == reqwest::StatusCode::GONE
                || status == reqwest::StatusCode::NOT_FOUND
            {
                Err(SendError::gone())
            } else if status.as_u16() == 429 || status.is_server_error() {
                Err(SendError::retry(format!("push service answered {status}")))
            } else {
                Err(SendError::permanent(format!(
                    "push service answered {status}"
                )))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> Vec<u8> {
        B64.decode(s).unwrap()
    }

    /// RFC 8291 section 5 and appendix A.
    #[test]
    fn rfc_8291_test_vector() {
        let sender =
            SecretKey::from_slice(&b64("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let ua_public = b64(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        );
        let auth = b64("BTBZMqHH6r4Tts7J_aSIgg");
        let salt: [u8; 16] = b64("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let body = encrypt_with(
            b"When I grow up, I want to be a watermelon",
            &ua_public,
            &auth,
            &salt,
            &sender,
        )
        .unwrap();
        let expected = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml\
                        mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT\
                        pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";
        assert_eq!(B64.encode(&body), expected);
        assert_eq!(body.len(), 144); // the RFC example header says 145, a known erratum
    }

    #[test]
    fn vapid_header_is_a_valid_es256_jwt() {
        use p256::ecdsa::signature::Verifier;
        let vapid = Vapid::from_bytes(&[7u8; 32]).unwrap();
        let url = url::Url::parse("https://push.example.net/push/abc").unwrap();
        let header = vapid
            .authorization(&url, "mailto:a@example.org", 1_700_000_000)
            .unwrap();
        let rest = header.strip_prefix("vapid t=").unwrap();
        let (token, key) = rest.split_once(", k=").unwrap();
        assert_eq!(key, vapid.public_key());
        let (input, sig) = token.rsplit_once('.').unwrap();
        let sig = Signature::from_slice(&b64(sig)).unwrap();
        let verifying = *SigningKey::from(&vapid.secret).verifying_key();
        verifying.verify(input.as_bytes(), &sig).unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&b64(input.split('.').nth(1).unwrap())).unwrap();
        assert_eq!(claims["aud"], "https://push.example.net");
        assert_eq!(claims["sub"], "mailto:a@example.org");
    }

    #[test]
    fn endpoints_are_restricted() {
        assert!(check_endpoint("https://fcm.googleapis.com/fcm/send/x").is_ok());
        assert!(check_endpoint("http://fcm.googleapis.com/x").is_err());
        assert!(check_endpoint("https://127.0.0.1/x").is_err());
        assert!(check_endpoint("https://localhost/x").is_err());
        assert!(check_endpoint("https://[::1]/x").is_err());
        assert!(check_endpoint("https://nas/x").is_err());
        for ok in [
            "https://updates.push.services.mozilla.com/wpush/v2/x",
            "https://web.push.apple.com/x",
            "https://db5.notify.windows.com/?token=x",
            "https://FCM.googleapis.com/x",
        ] {
            assert!(check_endpoint(ok).is_ok(), "{ok}");
        }
        for bad in [
            "https://10.0.0.1.nip.io/x",
            "https://router.lan/x",
            "https://example.com/x",
            "https://push.example.net/x",
            "https://evilpush.apple.com.evil.net/x",
            "https://notpush.apple.com/x",
            "https://fcm.googleapis.com.evil.net/x",
            "https://10.0.0.1/x",
        ] {
            assert!(check_endpoint(bad).is_err(), "{bad}");
        }
        assert!(check_endpoint("https://u:p@fcm.googleapis.com/x").is_err());
    }

    #[test]
    fn oversize_payload_is_refused() {
        let sender = random_secret().unwrap();
        let ua = public_bytes(&random_secret().unwrap().public_key());
        let r = encrypt_with(&vec![0; MAX_PAYLOAD + 1], &ua, &[0; 16], &[0; 16], &sender);
        assert!(matches!(r, Err(WebPushError::TooLarge)));
    }
}
