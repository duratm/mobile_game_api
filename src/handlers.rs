use axum::{
    extract::{State, Json},
    http::{StatusCode, HeaderMap},
};
use tracing::{info, error};

use crate::auth;
use crate::db;
use crate::models::{GameState, LoginRequest, PurchaseRequest};
use crate::services;
use crate::AppState;

/// POST /auth/login
/// Authenticate user with Google ID token and return their game state
pub async fn login_handler(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<GameState>, StatusCode> {
    info!("Login request received");

    // Verify Google token
    let google_id = auth::verify_google_token(&state.http_client, &payload.id_token)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    info!("Login successful for user: {}", google_id);

    // Create user if not exists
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

/// POST /game/sync
/// Sync client game state with server, resolving conflicts
pub async fn sync_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(client_state): Json<GameState>,
) -> Result<Json<GameState>, StatusCode> {
    let google_id = auth::extract_auth_token(&state.http_client, &headers).await?;
    info!("Sync request for user: {}", google_id);

    // Fetch current DB state
    let db_state = db::fetch_user_state(&state.db, &google_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // Merge states using maximum progress strategy
    let merged_state = services::merge_game_states(&client_state, &db_state);

    // Save merged state to DB
    db::update_user_state(
        &state.db,
        &google_id,
        merged_state.coins,
        merged_state.multiplier,
        merged_state.active_skin_id,
        merged_state.active_upgrade_id,
        merged_state.timestamp,
    )
    .await
    .map_err(|e| {
        error!("DB Error updating user state: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    // Update inventory with merged items
    for item_id in &merged_state.owned_items {
        db::add_item_to_inventory(&state.db, &google_id, *item_id)
            .await
            .map_err(|e| {
                error!("DB Error updating inventory: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;
    }

    Ok(Json(merged_state))
}

/// POST /game/purchase
/// Process an in-game purchase
pub async fn purchase_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(payload): Json<PurchaseRequest>,
) -> Result<Json<GameState>, StatusCode> {
    let google_id = auth::extract_auth_token(&state.http_client, &headers).await?;

    let game_state = services::process_purchase(&state.db, &google_id, &payload).await?;

    Ok(Json(game_state))
}

