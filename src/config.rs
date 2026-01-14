use std::env;

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub server_address: String,
    pub jwt_secret: String,
    pub google_client_id: String,
    pub token_expiry_secs: i64,
    pub ws_tick_rate_ms: u64,
}

impl Config {
    pub fn from_env() -> Self {
        let database_url = env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://postgres:password@localhost/game_db".to_string());

        let server_address = env::var("SERVER_ADDRESS")
            .unwrap_or_else(|_| "0.0.0.0:3000".to_string());

        let jwt_secret = env::var("JWT_SECRET")
            .unwrap_or_else(|_| "your-super-secret-key-minimum-32-chars".to_string());

        let google_client_id = env::var("GOOGLE_CLIENT_ID")
            .unwrap_or_else(|_| "56053128066-dkv7fifj55fsjp0nkja035kn2e1an71l.apps.googleusercontent.com".to_string());

        let token_expiry_secs = env::var("TOKEN_EXPIRY_SECS")
            .unwrap_or_else(|_| "3600".to_string())
            .parse()
            .unwrap_or(3600);

        let ws_tick_rate_ms = env::var("WS_TICK_RATE_MS")
            .unwrap_or_else(|_| "50".to_string())
            .parse()
            .unwrap_or(50);

        Config {
            database_url,
            server_address,
            jwt_secret,
            google_client_id,
            token_expiry_secs,
            ws_tick_rate_ms,
        }
    }
}

