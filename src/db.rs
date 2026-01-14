use sqlx::{PgPool, Row};

use crate::models::GameState;

/// Fetch complete game state for a user from the database
pub async fn fetch_user_state(pool: &PgPool, google_id: &str) -> Result<GameState, sqlx::Error> {
    let user_row = sqlx::query(
        "SELECT coins, multiplier, active_skin_id, active_upgrade_id, last_sync_timestamp
         FROM users WHERE google_id = $1"
    )
    .bind(google_id)
    .fetch_one(pool)
    .await?;

    let coins: i32 = user_row.get("coins");
    let multiplier: i32 = user_row.get("multiplier");
    let active_skin_id: i32 = user_row.get("active_skin_id");
    let active_upgrade_id: i32 = user_row.get("active_upgrade_id");
    let timestamp: i64 = user_row.get("last_sync_timestamp");

    let inventory_rows = sqlx::query("SELECT item_id FROM inventory WHERE user_id = $1")
        .bind(google_id)
        .fetch_all(pool)
        .await?;

    let owned_items: Vec<i32> = inventory_rows.iter().map(|row| row.get("item_id")).collect();

    Ok(GameState {
        coins,
        multiplier,
        owned_items,
        active_skin_id,
        active_upgrade_id,
        timestamp,
    })
}

/// Create a new user or do nothing if they already exist
pub async fn create_user_if_not_exists(pool: &PgPool, google_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO users (google_id, coins, multiplier, active_skin_id, active_upgrade_id, last_sync_timestamp)
         VALUES ($1, 0, 1, 0, 0, 0)
         ON CONFLICT (google_id) DO NOTHING"
    )
    .bind(google_id)
    .execute(pool)
    .await?;

    Ok(())
}

/// Update user's game state in the database
pub async fn update_user_state(
    pool: &PgPool,
    google_id: &str,
    coins: i32,
    multiplier: i32,
    active_skin_id: i32,
    active_upgrade_id: i32,
    timestamp: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE users
         SET coins = $1, multiplier = $2, active_skin_id = $3, active_upgrade_id = $4, last_sync_timestamp = $5
         WHERE google_id = $6"
    )
    .bind(coins)
    .bind(multiplier)
    .bind(active_skin_id)
    .bind(active_upgrade_id)
    .bind(timestamp)
    .bind(google_id)
    .execute(pool)
    .await?;

    Ok(())
}

/// Add an item to user's inventory (idempotent - does nothing if already exists)
pub async fn add_item_to_inventory(
    pool: &PgPool,
    google_id: &str,
    item_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO inventory (user_id, item_id)
         VALUES ($1, $2)
         ON CONFLICT DO NOTHING"
    )
    .bind(google_id)
    .bind(item_id)
    .execute(pool)
    .await?;

    Ok(())
}

/// Check if a user owns a specific item
pub async fn user_owns_item(
    pool: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    google_id: &str,
    item_id: i32,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("SELECT 1 FROM inventory WHERE user_id = $1 AND item_id = $2")
        .bind(google_id)
        .bind(item_id)
        .fetch_optional(&mut **pool)
        .await?;

    Ok(result.is_some())
}

/// Get user's coins and multiplier within a transaction
pub async fn get_user_coins_and_multiplier(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    google_id: &str,
) -> Result<(i32, i32), sqlx::Error> {
    let user_row = sqlx::query("SELECT coins, multiplier FROM users WHERE google_id = $1")
        .bind(google_id)
        .fetch_one(&mut **tx)
        .await?;

    let coins: i32 = user_row.get("coins");
    let multiplier: i32 = user_row.get("multiplier");

    Ok((coins, multiplier))
}

/// Update user's coins within a transaction
pub async fn update_user_coins(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    google_id: &str,
    new_coins: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE users SET coins = $1 WHERE google_id = $2")
        .bind(new_coins)
        .bind(google_id)
        .execute(&mut **tx)
        .await?;

    Ok(())
}

/// Update user's coins and multiplier within a transaction
pub async fn update_user_coins_and_multiplier(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    google_id: &str,
    new_coins: i32,
    new_multiplier: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE users SET coins = $1, multiplier = $2 WHERE google_id = $3")
        .bind(new_coins)
        .bind(new_multiplier)
        .bind(google_id)
        .execute(&mut **tx)
        .await?;

    Ok(())
}

/// Add an item to inventory within a transaction
pub async fn add_item_to_inventory_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    google_id: &str,
    item_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO inventory (user_id, item_id) VALUES ($1, $2)")
        .bind(google_id)
        .bind(item_id)
        .execute(&mut **tx)
        .await?;

    Ok(())
}

