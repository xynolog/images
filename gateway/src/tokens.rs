//! The token the gateway signs itself — a media token — with the key ring in
//! JWT_SECRET: comma-separated keys, whitespace around each
//! ignored, every one at least 32 characters. The first key signs; a token
//! signed by any key verifies, so the signing key can change without
//! invalidating what is outstanding (`JWT_SECRET=<new>,<old>`). A media token
//! names the knowledge base whose gateway minted it, and no other's gateway
//! accepts it, so two knowledge bases sharing a ring share no access. What a
//! media token is — its header, its `purpose` and its lifetime — is
//! protocol/specs/src/gateway/media-token.json's.

use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};
use xynolog::service_tables::gateway_media_token;
use xynolog::service_texts::{
    gateway_media_token_claims_checksum, gateway_media_token_claims_iss,
    gateway_media_token_claims_sub,
};
use xynolog::types::{
    GatewayMediaTokenClaimsPurpose, GatewayMediaTokenHeader, GatewayMediaTokenHeaderAlg,
    MediaTokenResponse,
};

pub struct KeyRing {
    /// The first key: the one that signs.
    signing: EncodingKey,
    /// Every key, the signing one first: each verifies.
    verifying: Vec<DecodingKey>,
    /// The domain of the knowledge base the gateway serves: the `iss` of every
    /// media token it mints, and of every one it accepts.
    domain: String,
    /// The JOSE header every media token carries.
    header: Header,
    /// The `purpose` every media token states.
    purpose: GatewayMediaTokenClaimsPurpose,
    /// `exp` less `iat`.
    lifetime_seconds: u64,
}

/// The algorithm the table names, as the JWT library knows it.
fn algorithm(alg: GatewayMediaTokenHeaderAlg) -> Algorithm {
    match alg {
        GatewayMediaTokenHeaderAlg::HS256 => Algorithm::HS256,
    }
}

/// The table's header, as the JWT library writes it.
fn header(stated: &GatewayMediaTokenHeader) -> Header {
    let mut header = Header::new(algorithm(stated.alg));
    header.typ = Some(stated.typ.as_str().to_owned());
    header
}

/// JWT_SECRET's keys, or why one cannot be a key; `KeyRing::new` refuses
/// none. The message never carries a key.
pub fn require_jwt_secret() -> Result<Vec<String>, String> {
    let raw = std::env::var("JWT_SECRET").ok().filter(|v| !v.is_empty()).ok_or_else(|| {
        "JWT_SECRET is not set. `xynolog start` generates one per knowledge base and injects it; set JWT_SECRET explicitly to override."
            .to_owned()
    })?;
    let ring: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
        .collect();
    if ring.iter().any(|key| key.chars().count() < 32) {
        return Err("JWT_SECRET must be at least 32 characters long (each value, if a comma-separated ring)".to_owned());
    }
    Ok(ring)
}

/// Why a token was refused.
#[derive(Debug, PartialEq)]
enum Refusal {
    Expired,
    Invalid,
}

#[derive(Serialize)]
struct MediaToken {
    purpose: GatewayMediaTokenClaimsPurpose,
    iss: String,
    sub: String,
    checksum: String,
    iat: u64,
    exp: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl KeyRing {
    /// The ring of `keys`, the first signing, or why there is none.
    pub fn new(keys: Vec<String>, domain: String) -> Result<KeyRing, String> {
        let refused = |error: jsonwebtoken::errors::Error| {
            format!("JWT_SECRET holds a key that cannot sign: {error}")
        };
        let first = keys
            .first()
            .ok_or_else(|| "JWT_SECRET is empty".to_owned())?;
        let media = gateway_media_token()
            .map_err(|error| format!("gateway/media-token.json cannot be read: {error}"))?;
        Ok(KeyRing {
            signing: EncodingKey::from_secret(first.as_bytes()).map_err(refused)?,
            verifying: keys
                .iter()
                .map(|key| DecodingKey::from_secret(key.as_bytes()).map_err(refused))
                .collect::<Result<_, _>>()?,
            domain,
            header: header(&media.header),
            purpose: media.claims.purpose,
            lifetime_seconds: media.lifetime_seconds,
        })
    }

    fn sign(&self, claims: &impl Serialize) -> Result<String, jsonwebtoken::errors::Error> {
        encode(&self.header, claims, &self.signing)
    }

    /// A token naming one file of one resource of this knowledge base, and
    /// nothing else, with how long it lives: the table's lifetime.
    pub fn media_token(
        &self,
        resource_id: &str,
        checksum: &str,
    ) -> Result<MediaTokenResponse, jsonwebtoken::errors::Error> {
        let iat = now();
        let token = self.sign(&MediaToken {
            purpose: self.purpose,
            iss: gateway_media_token_claims_iss(&self.domain),
            sub: gateway_media_token_claims_sub(resource_id),
            checksum: gateway_media_token_claims_checksum(checksum),
            iat,
            exp: iat.saturating_add(self.lifetime_seconds),
        })?;
        Ok(MediaTokenResponse {
            token,
            expires_in_seconds: self.lifetime_seconds,
        })
    }

    /// The claims of a token any key of the ring signed. Expiry and
    /// not-yet-valid belong to the token, not to the key, so they end the walk.
    fn verify_across(&self, token: &str) -> Result<Value, Refusal> {
        let mut validation = Validation::new(self.header.alg);
        validation.leeway = 0;
        validation.validate_nbf = true;
        validation.validate_aud = false;
        validation.required_spec_claims = HashSet::new();
        for key in &self.verifying {
            match decode::<Value>(token, key, &validation) {
                Ok(data) => return Ok(data.claims),
                Err(error) => match error.kind() {
                    ErrorKind::InvalidSignature => continue,
                    ErrorKind::ExpiredSignature => return Err(Refusal::Expired),
                    _ => return Err(Refusal::Invalid),
                },
            }
        }
        Err(Refusal::Invalid)
    }

    /// A media token this knowledge base's gateway minted for the file of
    /// `resource_id` that a read names by its `checksum`. A read that names
    /// none is no read of the token's file.
    pub fn verify_media(
        &self,
        token: &str,
        resource_id: &str,
        checksum: Option<&str>,
    ) -> Result<(), String> {
        let claims = match self.verify_across(token) {
            Ok(claims) => claims,
            Err(Refusal::Expired) => return Err("Media token expired".to_owned()),
            Err(_) => return Err("Invalid media token".to_owned()),
        };
        let claim = |name: &str| claims.get(name).and_then(Value::as_str);
        if claim("purpose") != Some(self.purpose.as_str()) {
            return Err("Invalid media token".to_owned());
        }
        if claim("iss") != Some(gateway_media_token_claims_iss(&self.domain).as_str()) {
            return Err("Media token of another knowledge base".to_owned());
        }
        if claim("sub") != Some(gateway_media_token_claims_sub(resource_id).as_str()) {
            return Err("Media token resource mismatch".to_owned());
        }
        let Some(checksum) = checksum else {
            return Err("Media token of a file, on a read that names none".to_owned());
        };
        if claim("checksum") != Some(gateway_media_token_claims_checksum(checksum).as_str()) {
            return Err("Media token file mismatch".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "0123456789abcdef0123456789abcdef";
    const NEW: &str = "fedcba9876543210fedcba9876543210";
    const DOMAIN: &str = "example.org:kb";
    const FILE: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const OTHER_FILE: &str = "cb8379ac2098aa165029e3938a51da0bcecfc008fd6795f401178647f96c5b34";

    /// A ring of `keys` for the knowledge base at `domain`.
    fn ring(keys: &[&str], domain: &str) -> KeyRing {
        KeyRing::new(
            keys.iter().map(|key| (*key).to_owned()).collect(),
            domain.to_owned(),
        )
        .unwrap()
    }

    #[test]
    fn a_media_token_opens_the_file_it_names_and_no_other() {
        let keys = ring(&[NEW], DOMAIN);
        let token = keys.media_token("r1", FILE).unwrap().token;
        assert_eq!(keys.verify_media(&token, "r1", Some(FILE)), Ok(()));
        for (resource, checksum) in [("r2", Some(FILE)), ("r1", Some(OTHER_FILE)), ("r1", None)] {
            assert!(
                keys.verify_media(&token, resource, checksum).is_err(),
                "{resource} {checksum:?}"
            );
        }
    }

    #[test]
    fn a_media_token_is_answered_with_the_time_it_lives() {
        let keys = ring(&[NEW], DOMAIN);
        let minted = keys.media_token("r1", FILE).unwrap();
        let claims = keys.verify_across(&minted.token).unwrap();
        let seconds = |name: &str| claims[name].as_u64().unwrap();
        assert_eq!(minted.expires_in_seconds, seconds("exp") - seconds("iat"));
    }

    #[test]
    fn a_media_token_naming_no_file_is_refused() {
        let keys = ring(&[NEW], DOMAIN);
        let iat = now();
        let token = keys
            .sign(&serde_json::json!({
                "purpose": keys.purpose,
                "iss": gateway_media_token_claims_iss(DOMAIN),
                "sub": gateway_media_token_claims_sub("r1"),
                "iat": iat,
                "exp": iat + keys.lifetime_seconds,
            }))
            .unwrap();
        for checksum in [Some(FILE), None] {
            assert!(
                keys.verify_media(&token, "r1", checksum).is_err(),
                "{checksum:?}"
            );
        }
    }

    #[test]
    fn a_media_token_signed_by_a_key_still_on_the_ring_verifies() {
        let token = ring(&[OLD], DOMAIN).media_token("r1", FILE).unwrap().token;
        let rotated = ring(&[NEW, OLD], DOMAIN);
        assert_eq!(rotated.verify_media(&token, "r1", Some(FILE)), Ok(()));
        assert!(
            ring(&[NEW], DOMAIN)
                .verify_media(&token, "r1", Some(FILE))
                .is_err()
        );
    }

    #[test]
    fn a_media_token_opens_nothing_of_another_knowledge_base_on_the_same_ring() {
        let token = ring(&[NEW], DOMAIN).media_token("r1", FILE).unwrap().token;
        assert_eq!(
            ring(&[NEW], "example.org:another-kb").verify_media(&token, "r1", Some(FILE)),
            Err("Media token of another knowledge base".to_owned())
        );
    }

    #[test]
    fn a_media_token_naming_no_knowledge_base_is_refused() {
        let keys = ring(&[NEW], DOMAIN);
        let iat = now();
        let token = keys
            .sign(&serde_json::json!({
                "purpose": keys.purpose,
                "sub": gateway_media_token_claims_sub("r1"),
                "checksum": gateway_media_token_claims_checksum(FILE),
                "iat": iat,
                "exp": iat + keys.lifetime_seconds,
            }))
            .unwrap();
        assert_eq!(
            keys.verify_media(&token, "r1", Some(FILE)),
            Err("Media token of another knowledge base".to_owned())
        );
    }
}
