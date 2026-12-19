//! Box identity tokens.
//!
//! Each Box holds its own Ed25519 key and signs a short-lived JWT (RFC 7519,
//! EdDSA per RFC 8037) for every MQTT connect, where it is the password, and
//! every `/api/box/*` request, where it is a `Bearer` token. The server stores
//! only each Box's public key, registered by the Gamemaster, so it holds no Box
//! secret, and removing a key revokes that Box.
//!
//! Only this one shape of token is accepted: header `{"alg":"EdDSA","typ":"JWT","kid":<box id>}`,
//! claims `sub` (the same box id), `aud`, `iat` and `exp`.

use std::fmt;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519},
};
use serde::{Deserialize, Serialize};

/// The `aud` every Box token must carry.
pub const AUDIENCE: &str = "gps-tag-server";
/// How long a minted token stays valid.
pub const TOKEN_LIFETIME_SECS: i64 = 300;
/// The clock difference tolerated between a Box and the server.
pub const CLOCK_SKEW_SECS: i64 = 60;
/// Longer than any token this module mints; anything bigger is refused unread.
const MAX_TOKEN_LEN: usize = 1024;
const ALG: &str = "EdDSA";
const TYP: &str = "JWT";

/// A box id is 1 to 64 lowercase letters, digits, `-` or `_`, so it is safe in
/// MQTT topics, client ids and URLs.
pub fn is_valid_box_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// The MQTT client id a Box connects with. The broker checks it against the token.
pub fn mqtt_client_id(box_id: &str) -> String {
    format!("gpstag-{box_id}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyError {
    /// The stored private key isn't a valid PKCS#8 Ed25519 key.
    InvalidPrivateKey,
    /// The public key isn't 32 bytes of unpadded base64url.
    InvalidPublicKey,
    /// The system random number generator failed.
    Random,
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPrivateKey => "not a PKCS#8 Ed25519 private key",
            Self::InvalidPublicKey => "a Box public key is 43 characters of base64url",
            Self::Random => "the system random number generator failed",
        })
    }
}

impl std::error::Error for KeyError {}

/// A Box's Ed25519 signing key.
pub struct BoxKey {
    pair: Ed25519KeyPair,
}

impl BoxKey {
    /// Generates a new key and returns it with its PKCS#8 encoding, to store.
    pub fn generate() -> Result<(Self, Vec<u8>), KeyError> {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| KeyError::Random)?;
        let key = Self::from_pkcs8(pkcs8.as_ref())?;
        Ok((key, pkcs8.as_ref().to_vec()))
    }

    pub fn from_pkcs8(pkcs8: &[u8]) -> Result<Self, KeyError> {
        Ed25519KeyPair::from_pkcs8(pkcs8)
            .map(|pair| Self { pair })
            .map_err(|_| KeyError::InvalidPrivateKey)
    }

    pub fn public_key(&self) -> PublicKey {
        let mut bytes = [0; 32];
        bytes.copy_from_slice(self.pair.public_key().as_ref());
        PublicKey(bytes)
    }

    /// A token for `box_id`, valid from `now_unix` for [`TOKEN_LIFETIME_SECS`].
    pub fn mint(&self, box_id: &str, now_unix: i64) -> String {
        let header = Header {
            alg: ALG.into(),
            typ: Some(TYP.into()),
            kid: box_id.into(),
        };
        let claims = Claims {
            sub: box_id.into(),
            aud: AUDIENCE.into(),
            iat: now_unix,
            exp: now_unix + TOKEN_LIFETIME_SECS,
        };
        let signing_input = format!("{}.{}", encode_json(&header), encode_json(&claims));
        let signature = self.pair.sign(signing_input.as_bytes());
        format!("{signing_input}.{}", B64.encode(signature.as_ref()))
    }
}

fn encode_json(value: &impl Serialize) -> String {
    // Serializing these plain structs can't fail.
    B64.encode(serde_json::to_vec(value).expect("token parts serialize"))
}

/// A Box's Ed25519 public key, written as unpadded base64url (43 characters).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey([u8; 32]);

impl PublicKey {
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        let bytes = B64
            .decode(text.trim())
            .map_err(|_| KeyError::InvalidPublicKey)?;
        bytes
            .try_into()
            .map(Self)
            .map_err(|_| KeyError::InvalidPublicKey)
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&B64.encode(self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    alg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    typ: Option<String>,
    kid: String,
}

/// The claims of a verified token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claims {
    pub sub: String,
    pub aud: String,
    pub iat: i64,
    pub exp: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    /// Not three base64url parts holding the expected header and claims.
    Malformed,
    /// No public key is registered for the token's box id.
    UnknownBox,
    BadSignature,
    WrongAudience,
    /// `sub` names a different box than the header's `kid`.
    SubjectMismatch,
    Expired,
    /// Issued in the future, beyond the allowed clock difference.
    NotYetValid,
    /// Valid for longer than [`TOKEN_LIFETIME_SECS`].
    LifetimeTooLong,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed token",
            Self::UnknownBox => "no key is registered for this box",
            Self::BadSignature => "bad signature",
            Self::WrongAudience => "token is for another audience",
            Self::SubjectMismatch => "token subject doesn't match its key id",
            Self::Expired => "token expired",
            Self::NotYetValid => "token issued in the future",
            Self::LifetimeTooLong => "token lifetime too long",
        })
    }
}

impl std::error::Error for TokenError {}

/// A token whose header has been read but whose signature isn't checked yet.
/// Look up the key for [`box_id`](Self::box_id), then call [`verify`](Self::verify).
pub struct UnverifiedToken<'a> {
    signing_input: &'a str,
    claims_b64: &'a str,
    signature: Vec<u8>,
    box_id: String,
}

impl<'a> UnverifiedToken<'a> {
    pub fn parse(token: &'a str) -> Result<Self, TokenError> {
        if token.len() > MAX_TOKEN_LEN {
            return Err(TokenError::Malformed);
        }
        let (signing_input, signature_b64) =
            token.rsplit_once('.').ok_or(TokenError::Malformed)?;
        let (header_b64, claims_b64) =
            signing_input.split_once('.').ok_or(TokenError::Malformed)?;
        let header: Header = decode_json(header_b64)?;
        if header.alg != ALG
            || header.typ.as_deref().is_some_and(|typ| typ != TYP)
            || !is_valid_box_id(&header.kid)
        {
            return Err(TokenError::Malformed);
        }
        let signature = B64
            .decode(signature_b64)
            .map_err(|_| TokenError::Malformed)?;
        Ok(Self {
            signing_input,
            claims_b64,
            signature,
            box_id: header.kid,
        })
    }

    /// The box id the token claims to be from (its `kid`), not yet proven.
    pub fn box_id(&self) -> &str {
        &self.box_id
    }

    /// Checks the signature with `key`, then the claims at `now_unix`.
    pub fn verify(self, key: &PublicKey, now_unix: i64) -> Result<Claims, TokenError> {
        UnparsedPublicKey::new(&ED25519, key.0)
            .verify(self.signing_input.as_bytes(), &self.signature)
            .map_err(|_| TokenError::BadSignature)?;
        let claims: Claims = decode_json(self.claims_b64)?;
        if claims.aud != AUDIENCE {
            return Err(TokenError::WrongAudience);
        }
        if claims.sub != self.box_id {
            return Err(TokenError::SubjectMismatch);
        }
        if claims.exp - claims.iat > TOKEN_LIFETIME_SECS {
            return Err(TokenError::LifetimeTooLong);
        }
        if claims.iat > now_unix + CLOCK_SKEW_SECS {
            return Err(TokenError::NotYetValid);
        }
        if claims.exp + CLOCK_SKEW_SECS <= now_unix {
            return Err(TokenError::Expired);
        }
        Ok(claims)
    }
}

fn decode_json<T: for<'de> Deserialize<'de>>(part: &str) -> Result<T, TokenError> {
    let bytes = B64.decode(part).map_err(|_| TokenError::Malformed)?;
    serde_json::from_slice(&bytes).map_err(|_| TokenError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn key() -> BoxKey {
        BoxKey::generate().unwrap().0
    }

    fn check(token: &str, key: &PublicKey, now: i64) -> Result<Claims, TokenError> {
        UnverifiedToken::parse(token)?.verify(key, now)
    }

    /// Signs arbitrary header and claims JSON, to build tokens `mint` never would.
    fn forge(key: &BoxKey, header: &str, claims: &str) -> String {
        let input = format!("{}.{}", B64.encode(header), B64.encode(claims));
        let sig = key.pair.sign(input.as_bytes());
        format!("{input}.{}", B64.encode(sig.as_ref()))
    }

    #[test]
    fn a_minted_token_verifies_with_its_key() {
        let key = key();
        let token = key.mint("box-1", NOW);
        let parsed = UnverifiedToken::parse(&token).unwrap();
        assert_eq!(parsed.box_id(), "box-1");
        let claims = parsed.verify(&key.public_key(), NOW + 10).unwrap();
        assert_eq!(
            claims,
            Claims { sub: "box-1".into(), aud: AUDIENCE.into(), iat: NOW, exp: NOW + TOKEN_LIFETIME_SECS }
        );
    }

    #[test]
    fn keys_survive_their_storage_formats() {
        let (key, pkcs8) = BoxKey::generate().unwrap();
        let reloaded = BoxKey::from_pkcs8(&pkcs8).unwrap();
        assert_eq!(reloaded.public_key(), key.public_key());
        let text = key.public_key().to_string();
        assert_eq!(text.len(), 43);
        assert_eq!(PublicKey::parse(&format!(" {text}\n")).unwrap(), key.public_key());
        assert_eq!(PublicKey::parse("c2hvcnQ"), Err(KeyError::InvalidPublicKey));
        assert_eq!(PublicKey::parse(&format!("{text}=")), Err(KeyError::InvalidPublicKey));
        assert!(BoxKey::from_pkcs8(b"not a key").is_err());
    }

    #[test]
    fn another_boxs_key_is_refused() {
        let token = key().mint("box-1", NOW);
        assert_eq!(check(&token, &key().public_key(), NOW), Err(TokenError::BadSignature));
    }

    #[test]
    fn a_tampered_token_is_refused() {
        let key = key();
        let token = key.mint("box-1", NOW);
        let (input, sig) = token.rsplit_once('.').unwrap();
        let (header, _) = input.split_once('.').unwrap();
        let later = Claims { sub: "box-1".into(), aud: AUDIENCE.into(), iat: NOW + 1000, exp: NOW + 1100 };
        let tampered = format!("{header}.{}.{sig}", encode_json(&later));
        assert_eq!(check(&tampered, &key.public_key(), NOW + 1000), Err(TokenError::BadSignature));
    }

    #[test]
    fn time_limits_allow_for_clock_difference() {
        let key = key();
        let public = key.public_key();
        let token = key.mint("box-1", NOW);
        assert!(check(&token, &public, NOW - CLOCK_SKEW_SECS).is_ok());
        assert_eq!(check(&token, &public, NOW - CLOCK_SKEW_SECS - 1), Err(TokenError::NotYetValid));
        let last = NOW + TOKEN_LIFETIME_SECS + CLOCK_SKEW_SECS - 1;
        assert!(check(&token, &public, last).is_ok());
        assert_eq!(check(&token, &public, last + 1), Err(TokenError::Expired));
    }

    #[test]
    fn only_the_one_token_shape_is_accepted() {
        let key = key();
        let public = key.public_key();
        let header = r#"{"alg":"EdDSA","typ":"JWT","kid":"box-1"}"#;
        let claims = |sub: &str, aud: &str, exp: i64| {
            format!(r#"{{"sub":"{sub}","aud":"{aud}","iat":{NOW},"exp":{exp}}}"#)
        };
        let ok = claims("box-1", AUDIENCE, NOW + 60);
        assert!(check(&forge(&key, header, &ok), &public, NOW).is_ok());
        // Without `typ` is fine too.
        assert!(check(&forge(&key, r#"{"alg":"EdDSA","kid":"box-1"}"#, &ok), &public, NOW).is_ok());

        for bad in [
            r#"{"alg":"none","typ":"JWT","kid":"box-1"}"#,
            r#"{"alg":"HS256","typ":"JWT","kid":"box-1"}"#,
            r#"{"alg":"EdDSA","typ":"JWE","kid":"box-1"}"#,
            r#"{"alg":"EdDSA","typ":"JWT","kid":"Box/1"}"#,
            r#"{"alg":"EdDSA","typ":"JWT","kid":"box-1","jku":"https://x"}"#,
            r#"{"alg":"EdDSA","typ":"JWT"}"#,
        ] {
            assert_eq!(check(&forge(&key, bad, &ok), &public, NOW).err(), Some(TokenError::Malformed), "{bad}");
        }
        assert_eq!(
            check(&forge(&key, header, &claims("box-2", AUDIENCE, NOW + 60)), &public, NOW),
            Err(TokenError::SubjectMismatch)
        );
        assert_eq!(
            check(&forge(&key, header, &claims("box-1", "elsewhere", NOW + 60)), &public, NOW),
            Err(TokenError::WrongAudience)
        );
        assert_eq!(
            check(&forge(&key, header, &claims("box-1", AUDIENCE, NOW + TOKEN_LIFETIME_SECS + 1)), &public, NOW),
            Err(TokenError::LifetimeTooLong)
        );
        let extra = format!(r#"{{"sub":"box-1","aud":"{AUDIENCE}","iat":{NOW},"exp":{},"admin":true}}"#, NOW + 60);
        assert_eq!(check(&forge(&key, header, &extra), &public, NOW), Err(TokenError::Malformed));
        for junk in ["", "a.b", "a.b.c.d", "!!.??.**", &"x".repeat(MAX_TOKEN_LEN + 1)] {
            assert_eq!(UnverifiedToken::parse(junk).err(), Some(TokenError::Malformed), "{junk}");
        }
    }

    #[test]
    fn box_ids_are_topic_safe() {
        assert!(is_valid_box_id("box-1"));
        assert!(is_valid_box_id(&"a".repeat(64)));
        for bad in ["", "Box-1", "box/1", "box+", "box#", "box 1", &"a".repeat(65)] {
            assert!(!is_valid_box_id(bad), "{bad}");
        }
        assert_eq!(mqtt_client_id("box-1"), "gpstag-box-1");
    }
}
