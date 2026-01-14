use axum::http::{HeaderMap, StatusCode};
use jsonwebtoken::{decode, decode_header, DecodingKey, Validation, Algorithm};
use reqwest::Client;
use tracing::{debug, error};

use crate::models::{Claims, JwkSet};

const GOOGLE_CERTS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";
const GOOGLE_CLIENT_ID: &str = "56053128066-dkv7fifj55fsjp0nkja035kn2e1an71l.apps.googleusercontent.com";

/// Extract and verify the Bearer token from Authorization header
pub async fn extract_auth_token(client: &Client, headers: &HeaderMap) -> Result<String, StatusCode> {
    let auth_header = headers.get("Authorization")
        .and_then(|val| val.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if !auth_header.starts_with("Bearer ") {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let token = &auth_header[7..];
    verify_google_token(client, token).await
        .map_err(|_| StatusCode::UNAUTHORIZED)
}

/// Verify Google ID token and return the user's Google ID
///
/// NOTE: In production, the JWKS response should be cached to avoid
/// fetching Google's public keys on every request.
pub async fn verify_google_token(
    client: &Client,
    token: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    debug!("Verifying token: {:.20}...", token);

    // 1. Decode Header to find 'kid'
    let header = decode_header(token).map_err(|e| {
        error!("Failed to decode token header: {}", e);
        e
    })?;

    let kid = header.kid.ok_or_else(|| {
        let e = "Token header missing 'kid'";
        error!("{}", e);
        e
    })?;

    debug!("Token 'kid' found: {}", kid);

    // 2. Fetch Google's Public Keys
    let jwks: JwkSet = client.get(GOOGLE_CERTS_URL)
        .send()
        .await?
        .json()
        .await?;

    // 3. Find matching key
    let key = jwks.keys.iter().find(|k| k.kid == kid).ok_or_else(|| {
        let e = format!("Matching key not found for kid: {}", kid);
        error!("{}", e);
        "Matching key not found"
    })?;

    debug!("Found valid key for kid: {}", kid);

    // 4. Construct Decoding Key
    let decoding_key = DecodingKey::from_rsa_components(&key.n, &key.e)?;

    // 5. Validation Configuration
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[GOOGLE_CLIENT_ID]);
    validation.set_issuer(&["https://accounts.google.com", "accounts.google.com"]);

    // 6. Decode and verify token
    let token_data = decode::<Claims>(token, &decoding_key, &validation).map_err(|e| {
        error!("Token validation failed during decode: {}", e);
        e
    })?;

    debug!("Token signature verified successfully. User: {}", token_data.claims.sub);

    Ok(token_data.claims.sub)
}

