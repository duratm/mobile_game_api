use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct GameState {
    pub coins: i32,
    pub multiplier: i32,
    pub owned_items: Vec<i32>,
    pub active_skin_id: i32,
    pub active_upgrade_id: i32,
    pub timestamp: i64,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub id_token: String,
}

#[derive(Deserialize)]
pub struct PurchaseRequest {
    pub item_id: i32,
    pub price: i32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String, // Google User ID
    pub aud: String,
    pub exp: usize,
}

#[derive(Deserialize)]
pub struct JwkKey {
    pub kid: String,
    pub n: String,
    pub e: String,
}

#[derive(Deserialize)]
pub struct JwkSet {
    pub keys: Vec<JwkKey>,
}



