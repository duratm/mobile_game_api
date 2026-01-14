mod auth;
mod config;
mod db;
mod handlers;
mod models;
mod services;

use axum::{routing::post, Router};
use reqwest::Client;
use sqlx::{postgres::PgPoolOptions, PgPool};
use tower_http::trace::TraceLayer;
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use crate::config::Config;
use crate::handlers::{login_handler, purchase_handler, sync_handler};

#[derive(Clone)]
pub struct AppState {
    db: PgPool,
    http_client: Client,
}

#[tokio::main]
async fn main() {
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
        .max_connections(5)
        .connect(&config.database_url)
        .await
        .expect("Failed to connect to Database. Ensure Postgres is running and DATABASE_URL is set.");

    // Run migrations
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    // Initialize app state
    let state = AppState {
        db: pool,
        http_client: Client::new(),
    };

    // Build router
    let app = Router::new()
        .route("/auth/login", post(login_handler))
        .route("/game/sync", post(sync_handler))
        .route("/game/purchase", post(purchase_handler))
        .with_state(state)
        .layer(TraceLayer::new_for_http());

    // Start server
    let listener = tokio::net::TcpListener::bind(&config.server_address)
        .await
        .unwrap();
    info!("Server listening on {}", listener.local_addr().unwrap());
    axum::serve(listener, app).await.unwrap();
}

