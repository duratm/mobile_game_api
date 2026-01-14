use axum::{
    extract::{Json, State},
    http::{HeaderMap, StatusCode},
};
use chrono::Utc;
use sqlx::PgPool;
use tracing::{error, info};

use crate::auth;
use crate::db;
use crate::models::{
    AuthResponse, ErrorResponse, GameState, GoogleAuthRequest, GuestLoginRequest,
    LegacyLoginRequest, Player, PurchaseRequest,
};
use crate::services;
use crate::AppState;

// ============================================
// Auth Handlers
// ============================================

/// POST /auth/google - Google OAuth Authentication
pub async fn google_auth_handler(
    State(state): State<AppState>,
    Json(payload): Json<GoogleAuthRequest>,
) -> Result<Json<AuthResponse>, (StatusCode, Json<ErrorResponse>)> {
    info!("Google auth request received");

    // Verify Google token
    let token_info = auth::verify_google_token_via_http(
        &state.http_client,
        &payload.google_id_token,
        &state.config.google_client_id,
    )
    .await
    .map_err(|e| {
        error!("Google token verification failed: {}", e);
        (
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error: "INVALID_TOKEN".to_string(),
                message: e,
            }),
        )
    })?;

    let google_id = &token_info.sub;
    let display_name = token_info.name.unwrap_or_else(|| {
        token_info
            .email
            .as_ref()
            .map(|e| e.split('@').next().unwrap_or("Player").to_string())
            .unwrap_or_else(|| "Player".to_string())
    });

    // Find or create player
    let player = find_or_create_google_player(&state.db, google_id, &token_info.email, &display_name)
        .await
        .map_err(|e| {
            error!("Database error: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "SERVER_ERROR".to_string(),
                    message: "Failed to create or find player".to_string(),
                }),
            )
        })?;

    // Generate JWT
    let token = auth::create_jwt(
        &player.id.to_string(),
        &player.display_name,
        "google",
        &state.config.jwt_secret,
        state.config.token_expiry_secs,
    )
    .map_err(|e| {
        error!("JWT creation failed: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "SERVER_ERROR".to_string(),
                message: "Failed to create token".to_string(),
            }),
        )
    })?;

    info!("Google auth successful for player: {}", player.id);

    Ok(Json(AuthResponse {
        token,
        player_id: format!("player_{}", player.id),
        player_name: player.display_name,
        expires_in: state.config.token_expiry_secs,
    }))
}

/// POST /auth/guest - Guest Authentication
pub async fn guest_auth_handler(
    State(state): State<AppState>,
    Json(payload): Json<GuestLoginRequest>,
) -> Result<Json<AuthResponse>, (StatusCode, Json<ErrorResponse>)> {
    info!("Guest auth request received");

    let display_name = payload.display_name.trim();

    // Validate display name: 2-20 characters, alphanumeric + spaces
    if display_name.len() < 2 || display_name.len() > 20 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "INVALID_NAME".to_string(),
                message: "Display name must be 2-20 characters".to_string(),
            }),
        ));
    }

    if !display_name.chars().all(|c| c.is_alphanumeric() || c == ' ') {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "INVALID_NAME".to_string(),
                message: "Display name can only contain letters, numbers, and spaces".to_string(),
            }),
        ));
    }

    // Generate guest ID
    let guest_id = format!("guest_{}", uuid::Uuid::new_v4());

    // Create guest player
    let player = create_guest_player(&state.db, &guest_id, display_name)
        .await
        .map_err(|e| {
            error!("Database error creating guest: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "SERVER_ERROR".to_string(),
                    message: "Failed to create guest player".to_string(),
                }),
            )
        })?;

    // Generate JWT
    let token = auth::create_jwt(
        &player.id.to_string(),
        &player.display_name,
        "guest",
        &state.config.jwt_secret,
        state.config.token_expiry_secs,
    )
    .map_err(|e| {
        error!("JWT creation failed: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "SERVER_ERROR".to_string(),
                message: "Failed to create token".to_string(),
            }),
        )
    })?;

    info!("Guest auth successful for player: {}", player.id);

    Ok(Json(AuthResponse {
        token,
        player_id: guest_id,
        player_name: player.display_name,
        expires_in: state.config.token_expiry_secs,
    }))
}

/// POST /auth/refresh - Token Refresh
pub async fn refresh_token_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> Result<Json<AuthResponse>, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &state.config.jwt_secret).map_err(|(_status, error_code)| {
        (
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error: error_code.clone(),
                message: match error_code.as_str() {
                    "TOKEN_EXPIRED" => "Token has expired".to_string(),
                    "INVALID_TOKEN" => "Invalid token".to_string(),
                    _ => "Unauthorized".to_string(),
                },
            }),
        )
    })?;

    // Verify player still exists
    let player_id: i32 = claims.sub.parse().unwrap_or(0);
    let player = get_player_by_id(&state.db, player_id)
        .await
        .map_err(|e| {
            error!("Database error: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "SERVER_ERROR".to_string(),
                    message: "Failed to fetch player".to_string(),
                }),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "NOT_FOUND".to_string(),
                    message: "Player not found".to_string(),
                }),
            )
        })?;

    // Generate new JWT
    let token = auth::create_jwt(
        &player.id.to_string(),
        &player.display_name,
        &player.auth_type,
        &state.config.jwt_secret,
        state.config.token_expiry_secs,
    )
    .map_err(|e| {
        error!("JWT creation failed: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "SERVER_ERROR".to_string(),
                message: "Failed to create token".to_string(),
            }),
        )
    })?;

    let player_id_str = if player.auth_type == "guest" {
        player.guest_id.unwrap_or_else(|| format!("player_{}", player.id))
    } else {
        format!("player_{}", player.id)
    };

    Ok(Json(AuthResponse {
        token,
        player_id: player_id_str,
        player_name: player.display_name,
        expires_in: state.config.token_expiry_secs,
    }))
}

/// POST /auth/login - Legacy login (backward compatibility)
pub async fn login_handler(
    State(state): State<AppState>,
    Json(payload): Json<LegacyLoginRequest>,
) -> Result<Json<GameState>, StatusCode> {
    info!("Legacy login request received");

    // Verify Google token using legacy method
    let google_id = auth::verify_google_token(&state.http_client, &payload.id_token)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    info!("Legacy login successful for user: {}", google_id);

    // Create user if not exists (in old users table for compatibility)
    db::create_user_if_not_exists(&state.db, &google_id)
        .await
        .map_err(|e| {
            error!("DB Error during login upsert: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    // Fetch and return game state
    let game_state = db::fetch_user_state(&state.db, &google_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(game_state))
}

// ============================================
// Game Handlers (Protected)
// ============================================

/// POST /game/sync - Sync client game state with server
pub async fn sync_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(client_state): Json<GameState>,
) -> Result<Json<GameState>, (StatusCode, Json<ErrorResponse>)> {
    // Try new JWT auth first, fall back to legacy Google token
    let player_identifier = match auth::extract_and_verify_jwt(&headers, &state.config.jwt_secret) {
        Ok(claims) => PlayerIdentifier::PlayerId(claims.sub.parse().unwrap_or(0)),
        Err(_) => {
            // Fall back to legacy Google token auth
            let google_id = auth::extract_auth_token(&state.http_client, &headers)
                .await
                .map_err(|_| {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(ErrorResponse {
                            error: "UNAUTHORIZED".to_string(),
                            message: "Invalid or missing token".to_string(),
                        }),
                    )
                })?;
            PlayerIdentifier::GoogleId(google_id)
        }
    };

    match player_identifier {
        PlayerIdentifier::PlayerId(player_id) => {
            info!("Sync request for player: {}", player_id);
            sync_player_state(&state.db, player_id, &client_state).await
        }
        PlayerIdentifier::GoogleId(google_id) => {
            info!("Sync request for user (legacy): {}", google_id);
            sync_legacy_user_state(&state, &google_id, &client_state).await
        }
    }
}

/// POST /game/purchase - Process an in-game purchase
pub async fn purchase_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(payload): Json<PurchaseRequest>,
) -> Result<Json<GameState>, (StatusCode, Json<ErrorResponse>)> {
    // Try new JWT auth first, fall back to legacy Google token
    let player_identifier = match auth::extract_and_verify_jwt(&headers, &state.config.jwt_secret) {
        Ok(claims) => PlayerIdentifier::PlayerId(claims.sub.parse().unwrap_or(0)),
        Err(_) => {
            let google_id = auth::extract_auth_token(&state.http_client, &headers)
                .await
                .map_err(|_| {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(ErrorResponse {
                            error: "UNAUTHORIZED".to_string(),
                            message: "Invalid or missing token".to_string(),
                        }),
                    )
                })?;
            PlayerIdentifier::GoogleId(google_id)
        }
    };

    match player_identifier {
        PlayerIdentifier::PlayerId(player_id) => {
            process_player_purchase(&state.db, player_id, &payload).await
        }
        PlayerIdentifier::GoogleId(google_id) => {
            // Legacy purchase flow
            let game_state = services::process_purchase(&state.db, &google_id, &payload)
                .await
                .map_err(|status| {
                    let (error, message) = match status {
                        StatusCode::FORBIDDEN => ("INSUFFICIENT_FUNDS", "Not enough coins"),
                        StatusCode::CONFLICT => ("ITEM_ALREADY_OWNED", "Item already owned"),
                        _ => ("SERVER_ERROR", "Failed to process purchase"),
                    };
                    (
                        status,
                        Json(ErrorResponse {
                            error: error.to_string(),
                            message: message.to_string(),
                        }),
                    )
                })?;
            Ok(Json(game_state))
        }
    }
}

// ============================================
// Helper Types and Functions
// ============================================

enum PlayerIdentifier {
    PlayerId(i32),
    GoogleId(String),
}

async fn find_or_create_google_player(
    pool: &PgPool,
    google_id: &str,
    email: &Option<String>,
    display_name: &str,
) -> Result<Player, sqlx::Error> {
    // Try to find existing player
    let existing = sqlx::query_as::<_, Player>("SELECT * FROM players WHERE google_id = $1")
        .bind(google_id)
        .fetch_optional(pool)
        .await?;

    match existing {
        Some(player) => {
            // Update last login
            sqlx::query("UPDATE players SET last_login_at = NOW() WHERE id = $1")
                .bind(player.id)
                .execute(pool)
                .await?;
            Ok(player)
        }
        None => {
            // Create new player
            sqlx::query_as::<_, Player>(
                r#"
                INSERT INTO players (google_id, email, display_name, auth_type, coins, multiplier, owned_items, active_skin_id, active_upgrade_id)
                VALUES ($1, $2, $3, 'google', 0, 1, '{}', 0, 0)
                RETURNING *
                "#,
            )
            .bind(google_id)
            .bind(email)
            .bind(display_name)
            .fetch_one(pool)
            .await
        }
    }
}

async fn create_guest_player(pool: &PgPool, guest_id: &str, display_name: &str) -> Result<Player, sqlx::Error> {
    sqlx::query_as::<_, Player>(
        r#"
        INSERT INTO players (guest_id, display_name, auth_type, coins, multiplier, owned_items, active_skin_id, active_upgrade_id)
        VALUES ($1, $2, 'guest', 0, 1, '{}', 0, 0)
        RETURNING *
        "#,
    )
    .bind(guest_id)
    .bind(display_name)
    .fetch_one(pool)
    .await
}

pub async fn get_player_by_id(pool: &PgPool, player_id: i32) -> Result<Option<Player>, sqlx::Error> {
    sqlx::query_as::<_, Player>("SELECT * FROM players WHERE id = $1")
        .bind(player_id)
        .fetch_optional(pool)
        .await
}

async fn sync_player_state(
    pool: &PgPool,
    player_id: i32,
    client_state: &GameState,
) -> Result<Json<GameState>, (StatusCode, Json<ErrorResponse>)> {
    let player = get_player_by_id(pool, player_id)
        .await
        .map_err(|e| {
            error!("Database error: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "SERVER_ERROR".to_string(),
                    message: "Failed to fetch player".to_string(),
                }),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "NOT_FOUND".to_string(),
                    message: "Player not found".to_string(),
                }),
            )
        })?;

    // Merge state (take maximum values, union of items)
    let merged_coins = std::cmp::max(player.coins, client_state.coins);
    let merged_multiplier = std::cmp::max(player.multiplier, client_state.multiplier);
    let mut merged_items: Vec<i32> = player.owned_items.clone();
    for item in &client_state.owned_items {
        if !merged_items.contains(item) {
            merged_items.push(*item);
        }
    }

    // Update database
    sqlx::query(
        r#"
        UPDATE players
        SET coins = $1, multiplier = $2, owned_items = $3,
            active_skin_id = $4, active_upgrade_id = $5
        WHERE id = $6
        "#,
    )
    .bind(merged_coins)
    .bind(merged_multiplier)
    .bind(&merged_items)
    .bind(client_state.active_skin_id)
    .bind(client_state.active_upgrade_id)
    .bind(player_id)
    .execute(pool)
    .await
    .map_err(|e| {
        error!("Database error updating player: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "SERVER_ERROR".to_string(),
                message: "Failed to update player state".to_string(),
            }),
        )
    })?;

    Ok(Json(GameState {
        coins: merged_coins,
        multiplier: merged_multiplier,
        owned_items: merged_items,
        active_skin_id: client_state.active_skin_id,
        active_upgrade_id: client_state.active_upgrade_id,
        timestamp: Utc::now().timestamp_millis(),
    }))
}

async fn sync_legacy_user_state(
    state: &AppState,
    google_id: &str,
    client_state: &GameState,
) -> Result<Json<GameState>, (StatusCode, Json<ErrorResponse>)> {
    // Fetch current DB state
    let db_state = db::fetch_user_state(&state.db, google_id).await.map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "SERVER_ERROR".to_string(),
                message: "Failed to fetch user state".to_string(),
            }),
        )
    })?;

    // Merge states using maximum progress strategy
    let merged_state = services::merge_game_states(client_state, &db_state);

    // Save merged state to DB
    db::update_user_state(
        &state.db,
        google_id,
        merged_state.coins,
        merged_state.multiplier,
        merged_state.active_skin_id,
        merged_state.active_upgrade_id,
        merged_state.timestamp,
    )
    .await
    .map_err(|e| {
        error!("DB Error updating user state: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "SERVER_ERROR".to_string(),
                message: "Failed to update user state".to_string(),
            }),
        )
    })?;

    // Update inventory with merged items
    for item_id in &merged_state.owned_items {
        db::add_item_to_inventory(&state.db, google_id, *item_id)
            .await
            .map_err(|e| {
                error!("DB Error updating inventory: {}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorResponse {
                        error: "SERVER_ERROR".to_string(),
                        message: "Failed to update inventory".to_string(),
                    }),
                )
            })?;
    }

    Ok(Json(merged_state))
}

async fn process_player_purchase(
    pool: &PgPool,
    player_id: i32,
    payload: &PurchaseRequest,
) -> Result<Json<GameState>, (StatusCode, Json<ErrorResponse>)> {
    let player = get_player_by_id(pool, player_id)
        .await
        .map_err(|e| {
            error!("Database error: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "SERVER_ERROR".to_string(),
                    message: "Failed to fetch player".to_string(),
                }),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "NOT_FOUND".to_string(),
                    message: "Player not found".to_string(),
                }),
            )
        })?;

    // Check sufficient funds
    if player.coins < payload.price {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "INSUFFICIENT_FUNDS".to_string(),
                message: "Not enough coins".to_string(),
            }),
        ));
    }

    let new_coins = player.coins - payload.price;
    let mut new_items = player.owned_items.clone();
    let mut new_multiplier = player.multiplier;

    // Item 99 = multiplier upgrade
    if payload.item_id == 99 {
        new_multiplier += 1;
    } else {
        // Check if already owned
        if new_items.contains(&payload.item_id) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "ITEM_ALREADY_OWNED".to_string(),
                    message: "You already own this item".to_string(),
                }),
            ));
        }
        new_items.push(payload.item_id);
    }

    // Update database
    sqlx::query("UPDATE players SET coins = $1, multiplier = $2, owned_items = $3 WHERE id = $4")
        .bind(new_coins)
        .bind(new_multiplier)
        .bind(&new_items)
        .bind(player_id)
        .execute(pool)
        .await
        .map_err(|e| {
            error!("Database error updating player: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "SERVER_ERROR".to_string(),
                    message: "Failed to update player".to_string(),
                }),
            )
        })?;

    Ok(Json(GameState {
        coins: new_coins,
        multiplier: new_multiplier,
        owned_items: new_items,
        active_skin_id: player.active_skin_id,
        active_upgrade_id: player.active_upgrade_id,
        timestamp: Utc::now().timestamp_millis(),
    }))
}

