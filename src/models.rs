use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ============================================
// Single-Player Game State
// ============================================

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameState {
    pub coins: i32,
    pub multiplier: i32,
    pub owned_items: Vec<i32>,
    pub active_skin_id: i32,
    pub active_upgrade_id: i32,
    #[serde(default)]
    pub timestamp: i64,
}

// ============================================
// Authentication Models
// ============================================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAuthRequest {
    pub google_id_token: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestLoginRequest {
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyLoginRequest {
    pub id_token: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthResponse {
    pub token: String,
    pub player_id: String,
    pub player_name: String,
    pub expires_in: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorResponse {
    pub error: String,
    pub message: String,
}

// ============================================
// JWT Claims
// ============================================

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Claims {
    pub sub: String,        // player_id
    pub name: String,       // display_name
    #[serde(rename = "type")]
    pub auth_type: String,  // "google" or "guest"
    pub exp: usize,         // expiration timestamp
    pub iat: usize,         // issued at
}

// Legacy claims for backward compatibility with Google token verification
#[derive(Debug, Serialize, Deserialize)]
pub struct GoogleTokenClaims {
    pub sub: String, // Google User ID
    pub aud: String,
    pub exp: usize,
}

// ============================================
// Google Token Verification
// ============================================

#[derive(Debug, Deserialize)]
pub struct GoogleTokenInfo {
    pub sub: String,           // Google user ID
    pub email: Option<String>,
    pub name: Option<String>,
    pub aud: String,           // Client ID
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

// ============================================
// Database Models
// ============================================

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Player {
    pub id: i32,
    pub google_id: Option<String>,
    pub guest_id: Option<String>,
    pub email: Option<String>,
    pub display_name: String,
    pub auth_type: String,
    // Single-player game state
    pub coins: i32,
    pub multiplier: i32,
    pub owned_items: Vec<i32>,
    pub active_skin_id: i32,
    pub active_upgrade_id: i32,
    // Multiplayer stats
    pub total_games_played: i32,
    pub total_wins: i32,
    pub total_losses: i32,
    pub high_score: i32,
    pub total_score: i64,
    pub skill_rating: i32,
    // Timestamps
    pub created_at: DateTime<Utc>,
    pub last_login_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseRequest {
    pub item_id: i32,
    pub price: i32,
}

// ============================================
// Multiplayer - Game Modes & Status
// ============================================

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GameMode {
    FreeForAll,
    TeamDeathmatch,
    Cooperative,
    Race,
}

impl std::fmt::Display for GameMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GameMode::FreeForAll => write!(f, "FREE_FOR_ALL"),
            GameMode::TeamDeathmatch => write!(f, "TEAM_DEATHMATCH"),
            GameMode::Cooperative => write!(f, "COOPERATIVE"),
            GameMode::Race => write!(f, "RACE"),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RoomStatus {
    Waiting,
    Starting,
    InProgress,
    Finished,
}

impl std::fmt::Display for RoomStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RoomStatus::Waiting => write!(f, "WAITING"),
            RoomStatus::Starting => write!(f, "STARTING"),
            RoomStatus::InProgress => write!(f, "IN_PROGRESS"),
            RoomStatus::Finished => write!(f, "FINISHED"),
        }
    }
}

// ============================================
// Multiplayer - Room Models
// ============================================
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RoomSettings {
    pub is_private: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    pub time_limit: i32,
    pub score_limit: i32,
    pub map_id: i32,
}

impl Default for RoomSettings {
    fn default() -> Self {
        Self {
            is_private: false,
            password: None,
            time_limit: 300,
            score_limit: 100,
            map_id: 1,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RoomPlayer {
    pub id: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub skin_id: i32,
    pub upgrade_id: i32,
    pub is_ready: bool,
    pub is_host: bool,
    pub score: i32,
    pub position_x: f64,
    pub position_y: f64,
}

impl RoomPlayer {
    pub fn new(id: String, display_name: String, is_host: bool) -> Self {
        Self {
            id,
            display_name,
            avatar_url: None,
            skin_id: 0,
            upgrade_id: 0,
            is_ready: false,
            is_host,
            score: 0,
            position_x: 0.0,
            position_y: 0.0,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameRoom {
    pub id: String,
    pub name: String,
    pub host_id: String,
    pub players: Vec<RoomPlayer>,
    pub max_players: i32,
    pub status: RoomStatus,
    pub game_mode: GameMode,
    pub created_at: i64,
    pub settings: RoomSettings,
}

impl GameRoom {
    pub fn new(
        id: String,
        name: String,
        host_id: String,
        host_name: String,
        max_players: i32,
        game_mode: GameMode,
        settings: RoomSettings,
    ) -> Self {
        let host_player = RoomPlayer::new(host_id.clone(), host_name, true);
        Self {
            id,
            name,
            host_id,
            players: vec![host_player],
            max_players: max_players.clamp(2, 8),
            status: RoomStatus::Waiting,
            game_mode,
            created_at: Utc::now().timestamp_millis(),
            settings,
        }
    }

    pub fn is_full(&self) -> bool {
        self.players.len() >= self.max_players as usize
    }

    pub fn add_player(&mut self, player: RoomPlayer) -> bool {
        if self.is_full() {
            return false;
        }
        if self.players.iter().any(|p| p.id == player.id) {
            return true;
        }
        self.players.push(player);
        true
    }

    pub fn remove_player(&mut self, player_id: &str) -> bool {
        let initial_len = self.players.len();
        self.players.retain(|p| p.id != player_id);
        self.players.len() < initial_len
    }

    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    pub fn set_new_host(&mut self) {
        if let Some(player) = self.players.first_mut() {
            player.is_host = true;
            self.host_id = player.id.clone();
        }
    }
}

// ============================================
// Multiplayer - REST API Requests/Responses
// ============================================

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CreateRoomRequest {
    pub name: String,
    pub max_players: i32,
    pub game_mode: GameMode,
    #[serde(default)]
    pub settings: Option<RoomSettings>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JoinRoomRequest {
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Deserialize, Debug)]
pub struct ListRoomsQuery {
    pub page: Option<i32>,
    #[serde(rename = "pageSize")]
    pub page_size: Option<i32>,
    #[serde(rename = "gameMode")]
    pub game_mode: Option<GameMode>,
    pub status: Option<RoomStatus>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ListRoomsResponse {
    pub rooms: Vec<GameRoom>,
    pub total_count: i32,
    pub page: i32,
    pub page_size: i32,
}

#[derive(Deserialize, Debug)]
pub struct ReadyQuery {
    pub ready: bool,
}

// ============================================
// Multiplayer - Matchmaking
// ============================================

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JoinQueueRequest {
    pub game_mode: GameMode,
    #[serde(default)]
    pub skill_rating: Option<i32>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MatchmakingStatus {
    Searching,
    Found,
    Cancelled,
    Timeout,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MatchmakingResponse {
    pub status: MatchmakingStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<GameRoom>,
    pub estimated_wait_time: i32,
    pub queue_position: i32,
}

// ============================================
// Multiplayer - Stats & Leaderboard
// ============================================

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStats {
    pub player_id: String,
    pub total_games_played: i32,
    pub total_wins: i32,
    pub total_losses: i32,
    pub win_rate: f64,
    pub high_score: i32,
    pub total_score: i64,
    pub skill_rating: i32,
    pub rank: String,
}

impl PlayerStats {
    pub fn calculate_rank(skill_rating: i32) -> String {
        match skill_rating {
            0..=999 => "Bronze".to_string(),
            1000..=1499 => "Silver".to_string(),
            1500..=1999 => "Gold".to_string(),
            2000..=2499 => "Platinum".to_string(),
            _ => "Diamond".to_string(),
        }
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LeaderboardEntry {
    pub rank: i32,
    pub player_id: String,
    pub player_name: String,
    pub score: i64,
    pub wins: i32,
    pub skill_rating: i32,
}

#[derive(Deserialize, Debug)]
pub struct LeaderboardQuery {
    #[serde(rename = "gameMode")]
    pub game_mode: Option<GameMode>,
    pub limit: Option<i32>,
}

// ============================================
// WebSocket Message Types
// ============================================

/// Messages sent from client to server
#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    JoinRoom {
        #[serde(rename = "roomId")]
        room_id: String,
        player: RoomPlayer,
    },
    LeaveRoom {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "playerId")]
        player_id: String,
    },
    PlayerReady {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "playerId")]
        player_id: String,
        #[serde(rename = "isReady")]
        is_ready: bool,
    },
    PlayerInput {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "playerId")]
        player_id: String,
        #[serde(rename = "inputX")]
        input_x: f64,
        #[serde(rename = "inputY")]
        input_y: f64,
        action: i32,
        timestamp: i64,
    },
    Chat {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "playerId")]
        player_id: String,
        #[serde(rename = "playerName")]
        player_name: String,
        message: String,
    },
}

/// Player state in game
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlayerGameState {
    pub player_id: String,
    pub position_x: f64,
    pub position_y: f64,
    pub velocity_x: f64,
    pub velocity_y: f64,
    pub rotation: f64,
    pub health: i32,
    pub score: i32,
    pub is_alive: bool,
    pub active_ability: i32,
}

/// Game object in the world
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameObject {
    pub id: String,
    #[serde(rename = "type")]
    pub object_type: String,
    pub position_x: f64,
    pub position_y: f64,
    pub is_active: bool,
}

/// Game event
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub player_id: String,
    pub timestamp: i64,
    pub data: HashMap<String, String>,
}

/// Full game state update
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GameStateUpdate {
    pub room_id: String,
    pub timestamp: i64,
    pub players: Vec<PlayerGameState>,
    pub game_objects: Vec<GameObject>,
    pub events: Vec<GameEvent>,
}

/// Messages sent from server to client
#[derive(Serialize, Debug, Clone)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    GameStateUpdate {
        state: GameStateUpdate,
    },
    PlayerJoined {
        #[serde(rename = "roomId")]
        room_id: String,
        player: RoomPlayer,
    },
    PlayerLeft {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "playerId")]
        player_id: String,
    },
    PlayerReady {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "playerId")]
        player_id: String,
        #[serde(rename = "isReady")]
        is_ready: bool,
    },
    RoomUpdate {
        room: GameRoom,
    },
    GameStarting {
        #[serde(rename = "roomId")]
        room_id: String,
        countdown: i32,
    },
    GameStarted {
        #[serde(rename = "roomId")]
        room_id: String,
    },
    GameEnded {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "winnerId")]
        winner_id: Option<String>,
        #[serde(rename = "finalScores")]
        final_scores: Vec<(String, i32)>,
    },
    Chat {
        #[serde(rename = "roomId")]
        room_id: String,
        #[serde(rename = "playerId")]
        player_id: String,
        #[serde(rename = "playerName")]
        player_name: String,
        message: String,
        timestamp: i64,
    },
    Error {
        code: i32,
        message: String,
    },
}



