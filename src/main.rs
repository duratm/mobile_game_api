mod auth;
mod config;
mod db;
mod game_state;
mod handlers;
mod models;
mod multiplayer_handlers;
mod server_game;
mod services;
mod websocket;

use axum::{
    body::Body,
    extract::Request,
    middleware::Next,
    response::Response,
    routing::{delete, get, post},
    Router,
};
use reqwest::Client;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use axum::body::Bytes;
use tower_http::{
    cors::{Any, CorsLayer},
    trace::TraceLayer,
};
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use crate::config::Config;
use crate::game_state::GameStateManager;
use crate::handlers::{
    google_auth_handler, guest_auth_handler, login_handler, purchase_handler,
    refresh_token_handler, sync_handler,
};
use crate::multiplayer_handlers::{
    create_room_handler, delete_room_handler, get_leaderboard_handler,
    get_matchmaking_status_handler, get_player_stats_handler, get_room_handler,
    join_queue_handler, join_room_handler, leave_queue_handler, leave_room_handler,
    list_rooms_handler, set_ready_handler, start_game_handler,
};
use crate::websocket::ws_handler;

#[derive(Clone)]
pub struct AppState {
    pub db: sqlx::PgPool,
    pub http_client: Client,
    pub config: Config,
}
use axum::middleware::from_fn;
use http_body_util::BodyExt;

pub async fn log_requests(
    req: Request<Body>,
    next: Next,
) -> Response {
    let (parts, body) = req.into_parts();

    let bytes = body.collect().await.unwrap().to_bytes();
    let body_str = format_body(&bytes);

    info!(
        method = %parts.method,
        uri = %parts.uri,
        body = %body_str,
        "incoming request"
    );

    let req = Request::from_parts(parts, Body::from(bytes));
    next.run(req).await
}

fn format_body(bytes: &Bytes) -> String {
    const MAX: usize = 8 * 1024;

    let slice = &bytes[..bytes.len().min(MAX)];
    match std::str::from_utf8(slice) {
        Ok(s) if bytes.len() > MAX => format!("{s}...[truncated]"),
        Ok(s) => s.to_string(),
        Err(_) => format!("<{} bytes binary>", bytes.len()),
    }
}


#[tokio::main]
async fn main() {
    // Load environment variables from .env file
    dotenvy::dotenv().ok();

    // Setup logging
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "game_api=debug,tower_http=debug".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    // Load configuration
    let config = Config::from_env();
    info!("Starting server with config: {:?}", config);

    // Connect to database
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&config.database_url)
        .await
        .expect("Failed to connect to Database. Ensure Postgres is running and DATABASE_URL is set.");

    // Run migrations
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    // Initialize app state
    let app_state = AppState {
        db: pool.clone(),
        http_client: Client::new(),
        config: config.clone(),
    };

    // Initialize game state manager for multiplayer
    let game_state = Arc::new(GameStateManager::new());

    // Spawn background tasks
    let game_state_loop = game_state.clone();
    tokio::spawn(async move {
        websocket::game_loop(game_state_loop).await;
    });

    let game_state_matchmaking = game_state.clone();
    tokio::spawn(async move {
        websocket::matchmaking_loop(game_state_matchmaking).await;
    });

    let game_state_cleanup = game_state.clone();
    tokio::spawn(async move {
        websocket::cleanup_loop(game_state_cleanup).await;
    });

    // CORS configuration
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    // Build router with all routes
    let app = Router::new()
        // ============================================
        // Authentication Routes (Public) - with /api prefix
        // ============================================
        .route("/api/auth/google", post(google_auth_handler))
        .route("/api/auth/guest", post(guest_auth_handler))
        .route("/api/auth/refresh", post(refresh_token_handler))
        .route("/api/auth/login", post(login_handler))
        // Legacy routes without /api prefix
        .route("/auth/google", post(google_auth_handler))
        .route("/auth/guest", post(guest_auth_handler))
        .route("/auth/refresh", post(refresh_token_handler))
        .route("/auth/login", post(login_handler))
        // ============================================
        // Single-Player Game Routes (Protected)
        // ============================================
        .route("/api/game/sync", post(sync_handler))
        .route("/api/game/purchase", post(purchase_handler))
        .route("/game/sync", post(sync_handler))
        .route("/game/purchase", post(purchase_handler))
        .with_state(app_state.clone())
        // ============================================
        // Multiplayer Room Routes (Protected)
        // ============================================
        .route("/api/rooms", post(create_room_handler))
        .route("/api/rooms", get(list_rooms_handler))
        .route("/api/rooms/:roomId", get(get_room_handler))
        .route("/api/rooms/:roomId/join", post(join_room_handler))
        .route("/api/rooms/:roomId/leave", post(leave_room_handler))
        .route("/api/rooms/:roomId/ready", post(set_ready_handler))
        .route("/api/rooms/:roomId/start", post(start_game_handler))
        .route("/api/rooms/:roomId", delete(delete_room_handler))
        // Legacy multiplayer routes
        .route("/multiplayer/rooms", post(create_room_handler))
        .route("/multiplayer/rooms", get(list_rooms_handler))
        .route("/multiplayer/rooms/:roomId", get(get_room_handler))
        .route("/multiplayer/rooms/:roomId/join", post(join_room_handler))
        .route("/multiplayer/rooms/:roomId/leave", post(leave_room_handler))
        .route("/multiplayer/rooms/:roomId/ready", post(set_ready_handler))
        .route("/multiplayer/rooms/:roomId/start", post(start_game_handler))
        .route("/multiplayer/rooms/:roomId", delete(delete_room_handler))
        .with_state((app_state.clone(), game_state.clone()))
        // ============================================
        // Matchmaking Routes (Protected)
        // ============================================
        .route("/api/matchmaking/join", post(join_queue_handler))
        .route("/api/matchmaking/leave", delete(leave_queue_handler))
        .route("/api/matchmaking/status", get(get_matchmaking_status_handler))
        // Legacy matchmaking routes
        .route("/multiplayer/matchmaking/queue", post(join_queue_handler))
        .route("/multiplayer/matchmaking/queue", delete(leave_queue_handler))
        .route("/multiplayer/matchmaking/status", get(get_matchmaking_status_handler))
        .with_state((app_state.clone(), game_state.clone()))
        // ============================================
        // Stats & Leaderboard Routes (Protected)
        // ============================================
        .route("/api/players/stats", get(get_player_stats_handler))
        .route("/api/leaderboard", get(get_leaderboard_handler))
        // Legacy stats routes
        .route("/multiplayer/stats", get(get_player_stats_handler))
        .route("/multiplayer/leaderboard", get(get_leaderboard_handler))
        .with_state(app_state.clone())
        // ============================================
        // WebSocket Route
        // ============================================
        .route("/ws", get(ws_handler))
        .with_state((config.clone(), game_state))
        .layer(cors)
        .layer(from_fn(log_requests))
        .layer(TraceLayer::new_for_http());

    // Start server
    let listener = tokio::net::TcpListener::bind(&config.server_address)
        .await
        .unwrap();
    info!("Server listening on {}", listener.local_addr().unwrap());
    axum::serve(listener, app).await.unwrap();
}

