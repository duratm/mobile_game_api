use axum::{
    extract::{Json, Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use std::sync::Arc;
use tracing::{error, info};

use crate::auth;
use crate::game_state::GameStateManager;
use crate::handlers::get_player_by_id;
use crate::models::{
    CreateRoomRequest, ErrorResponse, GameRoom, JoinQueueRequest, JoinRoomRequest,
    LeaderboardEntry, LeaderboardQuery, ListRoomsQuery, ListRoomsResponse, MatchmakingResponse,
    MatchmakingStatus, PlayerStats, ReadyQuery, RoomPlayer, SetReadyRequest,
};
use crate::AppState;

// ============================================
// Room Management Handlers
// ============================================

/// POST /multiplayer/rooms - Create a new room
pub async fn create_room_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Json(payload): Json<CreateRoomRequest>,
) -> Result<Json<GameRoom>, (StatusCode, Json<ErrorResponse>)> {
    info!("Creating room: {:?}", payload);
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id: i32 = claims.sub.parse().unwrap_or(0);
    let player = get_player_by_id(&app_state.db, player_id)
        .await
        .map_err(|_| make_server_error())?
        .ok_or_else(|| make_not_found_error("Player"))?;

    let room_id = format!("room_{}", uuid::Uuid::new_v4());

    // Use provided settings or generate default (which includes map_seed)
    let mut settings = payload.settings.unwrap_or_default();

    // Ensure map_seed is set (if user provided settings but no seed)
    if settings.map_seed == 0 {
        use rand::Rng;
        settings.map_seed = rand::thread_rng().gen::<i64>();
    }

    let room = GameRoom::new(
        room_id.clone(),
        payload.name,
        format!("player_{}", player.id),
        player.display_name,
        payload.max_players,
        payload.game_mode,
        settings,
    );

    game_state.create_room(room.clone());
    info!("Room created: {} with mapSeed: {}", room_id, room.settings.map_seed);

    Ok(Json(room))
}

/// GET /multiplayer/rooms - List available rooms
pub async fn list_rooms_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Query(query): Query<ListRoomsQuery>,
) -> Result<Json<ListRoomsResponse>, (StatusCode, Json<ErrorResponse>)> {
    let _claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let page = query.page.unwrap_or(0);
    let page_size = query.page_size.unwrap_or(20).min(100);

    let all_rooms = game_state.list_rooms();

    // Filter rooms
    let filtered_rooms: Vec<GameRoom> = all_rooms
        .into_iter()
        .filter(|r| {
            // Don't show private rooms in list
            if r.settings.is_private {
                return false;
            }
            // Filter by game mode if specified
            if let Some(mode) = &query.game_mode {
                if &r.game_mode != mode {
                    return false;
                }
            }
            // Filter by status if specified
            if let Some(status) = &query.status {
                if &r.status != status {
                    return false;
                }
            }
            true
        })
        .collect();

    let total_count = filtered_rooms.len() as i32;
    let start = (page * page_size) as usize;
    let rooms: Vec<GameRoom> = filtered_rooms
        .into_iter()
        .skip(start)
        .take(page_size as usize)
        .collect();

    Ok(Json(ListRoomsResponse {
        rooms,
        total_count,
        page,
        page_size,
    }))
}

/// GET /multiplayer/rooms/{roomId} - Get room details
pub async fn get_room_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Path(room_id): Path<String>,
) -> Result<Json<GameRoom>, (StatusCode, Json<ErrorResponse>)> {
    let _claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let room = game_state
        .get_room(&room_id)
        .ok_or_else(|| make_not_found_error("Room"))?;

    Ok(Json(room))
}

/// POST /multiplayer/rooms/{roomId}/join - Join a room
pub async fn join_room_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Path(room_id): Path<String>,
    Json(payload): Json<JoinRoomRequest>,
) -> Result<Json<GameRoom>, (StatusCode, Json<ErrorResponse>)> {
    info!("Joining room: {:?}", payload);
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id: i32 = claims.sub.parse().unwrap_or(0);
    let player = get_player_by_id(&app_state.db, player_id)
        .await
        .map_err(|_| make_server_error())?
        .ok_or_else(|| make_not_found_error("Player"))?;

    // Check room exists and get it
    let room = game_state
        .get_room(&room_id)
        .ok_or_else(|| make_not_found_error("Room"))?;

    info!("room {:?}", room);
    // Check room status
    if room.status == crate::models::RoomStatus::InProgress || room.status == crate::models::RoomStatus::Finished {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "ROOM_IN_PROGRESS".to_string(),
                message: "Cannot join a room that is already in progress".to_string(),
            }),
        ));
    }

    // Check if room is full
    if room.is_full() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "ROOM_FULL".to_string(),
                message: "Room is full".to_string(),
            }),
        ));
    }

    // Check password if room is private
    if room.settings.is_private {
        let provided_password = payload.password.as_deref().unwrap_or("");
        let room_password = room.settings.password.as_deref().unwrap_or("");
        if provided_password != room_password {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "INVALID_PASSWORD".to_string(),
                    message: "Invalid room password".to_string(),
                }),
            ));
        }
    }

    let room_player = RoomPlayer::new(
        format!("player_{}", player.id),
        player.display_name,
        false,
    );

    info!("ready to be updated with player {:?}", room_player);

    let updated_room = game_state
        .join_room(&room_id, room_player)
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "JOIN_FAILED".to_string(),
                    message: "Failed to join room".to_string(),
                }),
            )
        })?;

    info!("Player {} joined room {}", player_id, room_id);

    Ok(Json(updated_room))
}

/// POST /multiplayer/rooms/{roomId}/leave - Leave a room
pub async fn leave_room_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Path(room_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id = format!("player_{}", claims.sub);

    game_state.leave_room(&room_id, &player_id);
    info!("Player {} left room {}", player_id, room_id);

    Ok(StatusCode::OK)
}

/// POST /multiplayer/rooms/{roomId}/ready - Set ready status
pub async fn set_ready_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Path(room_id): Path<String>,
    Query(query): Query<ReadyQuery>,
    body: Option<Json<SetReadyRequest>>,
) -> Result<Json<GameRoom>, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id = format!("player_{}", claims.sub);

    // Prefer JSON body, fall back to query param
    let is_ready = body.map(|b| b.is_ready).unwrap_or(query.ready);

    let room = game_state
        .set_player_ready(&room_id, &player_id, is_ready)
        .ok_or_else(|| make_not_found_error("Room or player"))?;

    info!("Player {} set ready={} in room {}", player_id, is_ready, room_id);

    Ok(Json(room))
}

/// POST /multiplayer/rooms/{roomId}/start - Start the game (host only)
/// This now creates a server-authoritative game instance (v2)
pub async fn start_game_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Path(room_id): Path<String>,
) -> Result<Json<GameRoom>, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id = format!("player_{}", claims.sub);

    // Check if player is host
    let room = game_state
        .get_room(&room_id)
        .ok_or_else(|| make_not_found_error("Room"))?;

    if room.host_id != player_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "FORBIDDEN".to_string(),
                message: "Only the host can start the game".to_string(),
            }),
        ));
    }

    // Start v2 server-authoritative game
    let initial_state = game_state
        .start_game_v2(&room_id)
        .ok_or_else(|| make_server_error())?;

    // Get updated room
    let room = game_state
        .get_room(&room_id)
        .ok_or_else(|| make_not_found_error("Room"))?;

    // Broadcast game_started with initial state via WebSocket
    if let Some(tx) = game_state.get_room_broadcast(&room_id) {
        // Send the initial state as JSON
        let game_started_msg = serde_json::json!({
            "type": "game_started",
            "roomId": room_id,
            "initialState": initial_state
        });

        let _ = tx.send(crate::models::ServerMessage::GameStartedV2 {
            room_id: room_id.clone(),
            room: room.clone(),
            initial_state: Some(initial_state), // Initial state sent via custom JSON above
        });
    }

    info!("Game started (v2 server-authoritative) in room {}", room_id);

    Ok(Json(room))
}

/// DELETE /multiplayer/rooms/{roomId} - Delete room (host only)
pub async fn delete_room_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Path(room_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id = format!("player_{}", claims.sub);

    // Check if player is host
    let room = game_state
        .get_room(&room_id)
        .ok_or_else(|| make_not_found_error("Room"))?;

    if room.host_id != player_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "FORBIDDEN".to_string(),
                message: "Only the host can delete the room".to_string(),
            }),
        ));
    }

    game_state.delete_room(&room_id);
    info!("Room {} deleted", room_id);

    Ok(StatusCode::OK)
}

// ============================================
// Matchmaking Handlers
// ============================================

/// POST /multiplayer/matchmaking/queue - Join matchmaking queue
pub async fn join_queue_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
    Json(payload): Json<JoinQueueRequest>,
) -> Result<Json<MatchmakingResponse>, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id: i32 = claims.sub.parse().unwrap_or(0);
    let player = get_player_by_id(&app_state.db, player_id)
        .await
        .map_err(|_| make_server_error())?
        .ok_or_else(|| make_not_found_error("Player"))?;

    let skill_rating = payload.skill_rating.unwrap_or(player.skill_rating);
    let player_id_str = format!("player_{}", player.id);

    let (queue_position, estimated_wait) = game_state.join_queue(
        player_id_str,
        player.display_name,
        payload.game_mode,
        skill_rating,
    );

    info!("Player {} joined matchmaking queue", player_id);

    Ok(Json(MatchmakingResponse {
        status: MatchmakingStatus::Searching,
        room: None,
        estimated_wait_time: estimated_wait,
        queue_position,
    }))
}

/// DELETE /multiplayer/matchmaking/queue - Leave matchmaking queue
pub async fn leave_queue_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id = format!("player_{}", claims.sub);
    game_state.leave_queue(&player_id);

    info!("Player {} left matchmaking queue", player_id);

    Ok(StatusCode::OK)
}

/// GET /multiplayer/matchmaking/status - Get matchmaking status
pub async fn get_matchmaking_status_handler(
    headers: HeaderMap,
    State((app_state, game_state)): State<(AppState, Arc<GameStateManager>)>,
) -> Result<Json<MatchmakingResponse>, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id = format!("player_{}", claims.sub);

    let status = game_state.get_queue_status(&player_id);

    Ok(Json(status))
}

// ============================================
// Stats & Leaderboard Handlers
// ============================================

/// GET /multiplayer/stats - Get player stats
pub async fn get_player_stats_handler(
    headers: HeaderMap,
    State(app_state): State<AppState>,
) -> Result<Json<PlayerStats>, (StatusCode, Json<ErrorResponse>)> {
    let claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let player_id: i32 = claims.sub.parse().unwrap_or(0);
    let player = get_player_by_id(&app_state.db, player_id)
        .await
        .map_err(|_| make_server_error())?
        .ok_or_else(|| make_not_found_error("Player"))?;

    let win_rate = if player.total_games_played > 0 {
        player.total_wins as f64 / player.total_games_played as f64
    } else {
        0.0
    };

    Ok(Json(PlayerStats {
        player_id: format!("player_{}", player.id),
        total_games_played: player.total_games_played,
        total_wins: player.total_wins,
        total_losses: player.total_losses,
        win_rate,
        high_score: player.high_score,
        total_score: player.total_score,
        skill_rating: player.skill_rating,
        rank: PlayerStats::calculate_rank(player.skill_rating),
    }))
}

/// GET /multiplayer/leaderboard - Get leaderboard
pub async fn get_leaderboard_handler(
    headers: HeaderMap,
    State(app_state): State<AppState>,
    Query(query): Query<LeaderboardQuery>,
) -> Result<Json<Vec<LeaderboardEntry>>, (StatusCode, Json<ErrorResponse>)> {
    let _claims = auth::extract_and_verify_jwt(&headers, &app_state.config.jwt_secret)
        .map_err(|(_status, code)| make_auth_error(&code))?;

    let limit = query.limit.unwrap_or(100).min(100);

    let entries: Vec<LeaderboardEntry> = sqlx::query_as::<_, (i32, String, i64, i32, i32)>(
        r#"
        SELECT id, display_name, total_score, total_wins, skill_rating
        FROM players
        ORDER BY skill_rating DESC, total_score DESC
        LIMIT $1
        "#,
    )
    .bind(limit)
    .fetch_all(&app_state.db)
    .await
    .map_err(|e| {
        error!("Database error: {}", e);
        make_server_error()
    })?
    .into_iter()
    .enumerate()
    .map(|(i, (id, name, score, wins, rating))| LeaderboardEntry {
        rank: (i + 1) as i32,
        player_id: format!("player_{}", id),
        player_name: name,
        score,
        wins,
        skill_rating: rating,
    })
    .collect();

    Ok(Json(entries))
}

// ============================================
// Error Helpers
// ============================================

fn make_auth_error(code: &str) -> (StatusCode, Json<ErrorResponse>) {
    let message = match code {
        "TOKEN_EXPIRED" => "Token has expired",
        "INVALID_TOKEN" => "Invalid token",
        _ => "Unauthorized",
    };
    (
        StatusCode::UNAUTHORIZED,
        Json(ErrorResponse {
            error: code.to_string(),
            message: message.to_string(),
        }),
    )
}

fn make_server_error() -> (StatusCode, Json<ErrorResponse>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorResponse {
            error: "SERVER_ERROR".to_string(),
            message: "Internal server error".to_string(),
        }),
    )
}

fn make_not_found_error(entity: &str) -> (StatusCode, Json<ErrorResponse>) {
    (
        StatusCode::NOT_FOUND,
        Json(ErrorResponse {
            error: "NOT_FOUND".to_string(),
            message: format!("{} not found", entity),
        }),
    )
}

