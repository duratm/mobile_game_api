use axum::http::StatusCode;
use sqlx::PgPool;
use tracing::{error, info};

use crate::db;
use crate::models::{GameState, PurchaseRequest};

const MULTIPLIER_UPGRADE_ID: i32 = 99;

/// Merge client and server game states using maximum progress strategy
pub fn merge_game_states(client_state: &GameState, db_state: &GameState) -> GameState {
    // Maximum progress for coins and multiplier
    let new_coins = std::cmp::max(client_state.coins, db_state.coins);
    let new_multiplier = std::cmp::max(client_state.multiplier, db_state.multiplier);

    // Union of owned items
    let mut new_owned_items = db_state.owned_items.clone();
    for item in &client_state.owned_items {
        if !new_owned_items.contains(item) {
            new_owned_items.push(*item);
        }
    }

    // Use client's active settings
    let new_active_skin = client_state.active_skin_id;
    let new_active_upgrade = client_state.active_upgrade_id;
    let new_timestamp = chrono::Utc::now().timestamp();

    GameState {
        coins: new_coins,
        multiplier: new_multiplier,
        owned_items: new_owned_items,
        active_skin_id: new_active_skin,
        active_upgrade_id: new_active_upgrade,
        timestamp: new_timestamp,
    }
}

/// Process a purchase transaction
pub async fn process_purchase(
    pool: &PgPool,
    google_id: &str,
    purchase: &PurchaseRequest,
) -> Result<GameState, StatusCode> {
    info!("Processing purchase for user: {}, item_id: {}", google_id, purchase.item_id);

    // Start transaction
    let mut tx = pool.begin().await.map_err(|e| {
        error!("DB Error starting transaction: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    // Get current user data
    let (current_coins, mut current_multiplier) =
        db::get_user_coins_and_multiplier(&mut tx, google_id)
            .await
            .map_err(|e| {
                error!("DB Error checking user: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;

    // Verify sufficient funds
    if current_coins < purchase.price {
        error!("Insufficient funds: {} < {}", current_coins, purchase.price);
        return Err(StatusCode::FORBIDDEN);
    }

    if purchase.item_id == MULTIPLIER_UPGRADE_ID {
        // Handle multiplier upgrade
        let new_coins = current_coins - purchase.price;
        current_multiplier += 1;

        db::update_user_coins_and_multiplier(&mut tx, google_id, new_coins, current_multiplier)
            .await
            .map_err(|e| {
                error!("DB Error updating multiplier: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;
    } else {
        // Handle normal item purchase
        let already_owned = db::user_owns_item(&mut tx, google_id, purchase.item_id)
            .await
            .map_err(|e| {
                error!("DB Error checking inventory: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;

        if already_owned {
            info!("Item {} already owned by user {}.", purchase.item_id, google_id);
            // Don't charge for already owned items
        } else {
            let new_coins = current_coins - purchase.price;

            db::update_user_coins(&mut tx, google_id, new_coins)
                .await
                .map_err(|e| {
                    error!("DB Error updating coins: {}", e);
                    StatusCode::INTERNAL_SERVER_ERROR
                })?;

            db::add_item_to_inventory_tx(&mut tx, google_id, purchase.item_id)
                .await
                .map_err(|e| {
                    error!("DB Error adding inventory: {}", e);
                    StatusCode::INTERNAL_SERVER_ERROR
                })?;
        }
    }

    // Commit transaction
    tx.commit().await.map_err(|e| {
        error!("DB Error committing transaction: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    // Return updated game state
    db::fetch_user_state(pool, google_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

