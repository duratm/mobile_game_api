use axum::{
    extract::{State, Json},
    http::{StatusCode, HeaderMap},
    // response::{IntoResponse, Response},
    routing::post,
    Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgPoolOptions, PgPool, Row};
// use std::net::SocketAddr;
use jsonwebtoken::{decode, decode_header, DecodingKey, Validation, Algorithm};
use reqwest::Client;
// use std::collections::HashMap;
use tracing::{info, error, debug};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use tower_http::trace::TraceLayer;

#[derive(Clone)]
struct AppState {
    db: PgPool,
    http_client: Client, // For fetching Google certs
}

#[tokio::main]
async fn main() {
    // Setup logging
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "game_api=debug,tower_http=debug".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    // Setup environment
    let database_url = std::env::var("DATABASE_URL").unwrap_or("postgres://postgres:password@localhost/game_db".to_string());

    // Connect to DB
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Database. Ensure Postgres is running and DATABASE_URL is set.");

    // Run migrations
    // In production, might want to run this separately or handle errors gracefully
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    let state = AppState {
        db: pool,
        http_client: Client::new(),
    };

    let app = Router::new()
        .route("/auth/login", post(login_handler))
        .route("/game/sync", post(sync_handler))
        .route("/game/purchase", post(purchase_handler))
        .with_state(state)
        .layer(TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    info!("Server listening on {}", listener.local_addr().unwrap());
    axum::serve(listener, app).await.unwrap();
}

// --- Data Structures ---

#[derive(Serialize, Deserialize, Debug, Clone)]
struct GameState {
    coins: i32,
    multiplier: i32,
    owned_items: Vec<i32>,
    active_skin_id: i32,
    active_upgrade_id: i32,
    timestamp: i64,
}

#[derive(Deserialize)]
struct LoginRequest {
    id_token: String,
}

#[derive(Deserialize)]
struct PurchaseRequest {
    item_id: i32,
    price: i32,
}

// Google Token Claims
#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String, // Google User ID
    aud: String,
    exp: usize,
    // other fields like email, etc.
}

#[derive(Deserialize)]
struct JwkKey {
    kid: String,
    n: String,
    e: String,
    // alg: String,
    // kty: String,
}

#[derive(Deserialize)]
struct JwkSet {
    keys: Vec<JwkKey>,
}

// --- Handlers ---

async fn login_handler(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) ->  Result<Json<GameState>, StatusCode> {
    info!("Login request received");
    // 1. Verify Google Token
    let google_id = verify_google_token(&state.http_client, &payload.id_token).await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    info!("Login successful for user: {}", google_id);

    // 2. Query DB or Create User
    // Default: 0 coins, x1 multiplier
    let _ = sqlx::query(
        "INSERT INTO users (google_id, coins, multiplier, active_skin_id, active_upgrade_id, last_sync_timestamp)
         VALUES ($1, 0, 1, 0, 0, 0)
         ON CONFLICT (google_id) DO NOTHING"
    )
        .bind(&google_id)
        .execute(&state.db)
        .await
        .map_err(|e| {
            error!("DB Error during login upsert: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    // Fetch full state
    let game_state = fetch_user_state(&state.db, &google_id).await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(game_state))
}

async fn sync_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(client_state): Json<GameState>,
) -> Result<Json<GameState>, StatusCode> {
    let google_id = extract_auth_token(&state.http_client, &headers).await?;
    info!("Sync request for user: {}", google_id);

    // Fetch DB state
    let db_state = fetch_user_state(&state.db, &google_id).await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // Conflict Resolution: Maximum Progress
    let new_coins = std::cmp::max(client_state.coins, db_state.coins);
    let new_multiplier = std::cmp::max(client_state.multiplier, db_state.multiplier);

    // Union of owned items
    let mut new_owned_items = db_state.owned_items.clone();
    for item in client_state.owned_items {
        if !new_owned_items.contains(&item) {
            new_owned_items.push(item);
        }
    }

    // For active items and timestamp, we generally trust the client if it has progressed,
    // or maybe we should just take the client's latest if we consider the sync authoritative for settings.
    // However, the prompt only specified resolution strategy for coins, multiplier and inventory.
    // I will assume we update the DB with client's active settings, but use the merged values for progress.
    let new_active_skin = client_state.active_skin_id;
    let new_active_upgrade = client_state.active_upgrade_id;
    let new_timestamp = chrono::Utc::now().timestamp();

    // Save merged state to DB
    // Update Users table
    let _ = sqlx::query(
        "UPDATE users SET coins = $1, multiplier = $2, active_skin_id = $3, active_upgrade_id = $4, last_sync_timestamp = $5 WHERE google_id = $6"
    )
        .bind(new_coins)
        .bind(new_multiplier)
        .bind(new_active_skin)
        .bind(new_active_upgrade)
        .bind(new_timestamp)
        .bind(&google_id)
        .execute(&state.db)
        .await
        .map_err(|e| {
            error!("DB Error updating user state: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    // Update Inventory: Add items that are missing in DB
    // We already have the union in new_owned_items.
    // Optimization: Just try to insert all from client_state that are not in db_state?
    // Or just "INSERT ON CONFLICT DO NOTHING" for the union list is safest.
    for item_id in &new_owned_items {
        let _ = sqlx::query("INSERT INTO inventory (user_id, item_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(&google_id)
            .bind(item_id)
            .execute(&state.db)
            .await
            .map_err(|e| {
                error!("DB Error updating inventory: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;
    }

    let merged_state = GameState {
        coins: new_coins,
        multiplier: new_multiplier,
        owned_items: new_owned_items,
        active_skin_id: new_active_skin,
        active_upgrade_id: new_active_upgrade,
        timestamp: new_timestamp,
    };

    Ok(Json(merged_state))
}

async fn purchase_handler(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(payload): Json<PurchaseRequest>,
) -> Result<Json<GameState>, StatusCode> {
    let google_id = extract_auth_token(&state.http_client, &headers).await?;
    info!("Purchase request for user: {}, item_id: {}", google_id, payload.item_id);

    // Use a transaction for atomic purchase
    let mut tx = state.db.begin().await.map_err(|e| {
        error!("DB Error starting transaction: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    // 1. Fetch current user data (coins, multiplier, owned items check)
    let user_row = sqlx::query("SELECT coins, multiplier FROM users WHERE google_id = $1")
        .bind(&google_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            error!("DB Error checking user: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let current_coins: i32 = user_row.get("coins");
    let mut current_multiplier: i32 = user_row.get("multiplier");

    if current_coins < payload.price {
        error!("Insufficient funds: {} < {}", current_coins, payload.price);
        return Err(StatusCode::FORBIDDEN);
    }

    if payload.item_id == 99 {
        // Multiplier Upgrade
        // Deduct coins
        let new_coins = current_coins - payload.price;
        // Increment multiplier
        current_multiplier += 1;

        sqlx::query("UPDATE users SET coins = $1, multiplier = $2 WHERE google_id = $3")
            .bind(new_coins)
            .bind(current_multiplier)
            .bind(&google_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                error!("DB Error updating multiplier: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;

    } else {
        // Normal Item
        // Check if already owned
        let exists = sqlx::query("SELECT 1 FROM inventory WHERE user_id = $1 AND item_id = $2")
            .bind(&google_id)
            .bind(payload.item_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| {
                error!("DB Error checking inventory: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;

        if exists.is_some() {
            info!("Item {} already owned.", payload.item_id);
            // Already owned - we can just do nothing and return current state,
            // OR maybe we shouldn't charge?
            // "Check if item is already owned." -> Implicitly implied we shouldn't charge again or duplicate.
            // But if they clicked purchase, they expect it.
            // The logic: "Verify coins... Deduct coins... add item."
            // If already owned, typically we return success without deduction or fail.
            // I'll assume we don't deduct if already owned to be safe.
        } else {
            let new_coins = current_coins - payload.price;

            sqlx::query("UPDATE users SET coins = $1 WHERE google_id = $2")
                .bind(new_coins)
                .bind(&google_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                     error!("DB Error updating coins: {}", e);
                     StatusCode::INTERNAL_SERVER_ERROR
                })?;

            sqlx::query("INSERT INTO inventory (user_id, item_id) VALUES ($1, $2)")
                .bind(&google_id)
                .bind(payload.item_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    error!("DB Error adding inventory: {}", e);
                    StatusCode::INTERNAL_SERVER_ERROR
                })?;
        }
    }

    tx.commit().await.map_err(|e| {
        error!("DB Error committing transaction: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    // Return updated GameState
    let game_state = fetch_user_state(&state.db, &google_id).await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(game_state))
}

// Helper to fetch full GameState from DB
async fn fetch_user_state(pool: &PgPool, google_id: &str) -> Result<GameState, sqlx::Error> {
    let user_row = sqlx::query("SELECT coins, multiplier, active_skin_id, active_upgrade_id, last_sync_timestamp FROM users WHERE google_id = $1")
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

// --- Helpers ---

// A simplified extractor that gets "Authorization: Bearer <token>" and verifies it.
async fn extract_auth_token(client: &Client, headers: &HeaderMap) -> Result<String, StatusCode> {
    let auth_header = headers.get("Authorization")
        .and_then(|val| val.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if !auth_header.starts_with("Bearer ") {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let token = &auth_header[7..];
    verify_google_token(client, token).await.map_err(|_| StatusCode::UNAUTHORIZED)
}

// Real token verification is complex (Caching keys, etc).
// This is a simplified "Best Effort" implementation structure.
// For production, use a crate like `google-jwt-verify` or cache the JWKS properly.
async fn verify_google_token(client: &Client, token: &str) -> Result<String, Box<dyn std::error::Error>> {
    const GOOGLE_CERTS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";

    debug!("Verifying token: {:.20}...", token); // Log a snippet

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
    // NOTE: In production, CACHE this response! Do not fetch on every request.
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
    validation.set_audience(&["56053128066-dkv7fifj55fsjp0nkja035kn2e1an71l.apps.googleusercontent.com"]);
    validation.set_issuer(&["https://accounts.google.com", "accounts.google.com"]);

    // 6. Decode
    let token_data = decode::<Claims>(token, &decoding_key, &validation).map_err(|e| {
        error!("Token validation failed during decode: {}", e);
        e
    })?;

    debug!("Token signature verified successfully. User: {}", token_data.claims.sub);

    Ok(token_data.claims.sub)
}
