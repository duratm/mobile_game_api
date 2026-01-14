use axum::http::{HeaderMap, StatusCode};
use chrono::Utc;
use jsonwebtoken::{decode, decode_header, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use reqwest::Client;
use tracing::{debug, error};

use crate::models::{Claims, GoogleTokenClaims, GoogleTokenInfo, JwkSet};

const GOOGLE_CERTS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";

// ============================================
// JWT Helper Functions
// ============================================

/// Create a JWT token for a player
pub fn create_jwt(
    player_id: &str,
    player_name: &str,
    auth_type: &str,
    secret: &str,
    expiry_secs: i64,
) -> Result<String, jsonwebtoken::errors::Error> {
    let now = Utc::now().timestamp() as usize;
    let claims = Claims {
        sub: player_id.to_string(),
        name: player_name.to_string(),
        auth_type: auth_type.to_string(),
        exp: now + (expiry_secs as usize),
        iat: now,
    };

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
}

/// Verify a JWT token and return the claims
pub fn verify_jwt(token: &str, secret: &str) -> Result<Claims, jsonwebtoken::errors::Error> {
    let mut validation = Validation::default();
    validation.validate_exp = true;

    let token_data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )?;
    Ok(token_data.claims)
}

/// Extract and verify JWT from Authorization header
pub fn extract_and_verify_jwt(headers: &HeaderMap, secret: &str) -> Result<Claims, (StatusCode, String)> {
    let auth_header = headers
        .get("Authorization")
        .and_then(|val| val.to_str().ok())
        .ok_or((StatusCode::UNAUTHORIZED, "UNAUTHORIZED".to_string()))?;

    if !auth_header.starts_with("Bearer ") {
        return Err((StatusCode::UNAUTHORIZED, "UNAUTHORIZED".to_string()));
    }

    let token = &auth_header[7..];
    verify_jwt(token, secret).map_err(|e| {
        let error_str = e.to_string();
        if error_str.contains("ExpiredSignature") {
            (StatusCode::UNAUTHORIZED, "TOKEN_EXPIRED".to_string())
        } else {
            (StatusCode::UNAUTHORIZED, "INVALID_TOKEN".to_string())
        }
    })
}

// ============================================
// Google Token Verification
// ============================================

/// Verify Google ID token via Google's tokeninfo endpoint
pub async fn verify_google_token_via_http(
    client: &Client,
    id_token: &str,
    expected_client_id: &str,
) -> Result<GoogleTokenInfo, String> {
    let url = format!("https://oauth2.googleapis.com/tokeninfo?id_token={}", id_token);

    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Failed to verify token: {}", e))?;

    if !response.status().is_success() {
        return Err("Invalid Google token".to_string());
    }

    let token_info: GoogleTokenInfo = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse token info: {}", e))?;

    // Verify audience matches our client ID
    if token_info.aud != expected_client_id {
        return Err("Token audience mismatch".to_string());
    }

    Ok(token_info)
}

/// Legacy: Extract and verify the Bearer token from Authorization header (for backward compatibility)
pub async fn extract_auth_token(client: &Client, headers: &HeaderMap) -> Result<String, StatusCode> {
    let auth_header = headers
        .get("Authorization")
        .and_then(|val| val.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if !auth_header.starts_with("Bearer ") {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let token = &auth_header[7..];
    verify_google_token(client, token)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)
}

/// Legacy: Verify Google ID token using JWKS and return the user's Google ID
///
/// NOTE: In production, the JWKS response should be cached to avoid
/// fetching Google's public keys on every request.
pub async fn verify_google_token(
    client: &Client,
    token: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    debug!("Verifying token: {:.20}...", token);

    // 1. Decode Header to find 'kid'
    let header = decode_header(token).map_err(|e| {
        error!("Failed to decode token header: {}", e);
        e
    })?;

    let kid = header.kid.ok_or_else(|| {
        let e = "Token header missing 'kid'";
        error!("{}", e);
        Box::<dyn std::error::Error + Send + Sync>::from(e)
    })?;

    debug!("Token 'kid' found: {}", kid);

    // 2. Fetch Google's Public Keys
    let jwks: JwkSet = client.get(GOOGLE_CERTS_URL).send().await?.json().await?;

    // 3. Find matching key
    let key = jwks.keys.iter().find(|k| k.kid == kid).ok_or_else(|| {
        let e = format!("Matching key not found for kid: {}", kid);
        error!("{}", e);
        Box::<dyn std::error::Error + Send + Sync>::from("Matching key not found")
    })?;

    debug!("Found valid key for kid: {}", kid);

    // 4. Construct Decoding Key
    let decoding_key = DecodingKey::from_rsa_components(&key.n, &key.e)?;

    // 5. Validation Configuration - be lenient for legacy compatibility
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_issuer(&["https://accounts.google.com", "accounts.google.com"]);
    validation.validate_aud = false;

    // 6. Decode and verify token
    let token_data = decode::<GoogleTokenClaims>(token, &decoding_key, &validation).map_err(|e| {
        error!("Token validation failed during decode: {}", e);
        e
    })?;

    debug!(
        "Token signature verified successfully. User: {}",
        token_data.claims.sub
    );

    Ok(token_data.claims.sub)
}

