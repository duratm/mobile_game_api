use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Query, State,
    },
    response::IntoResponse,
};
use chrono::Utc;
use futures::{SinkExt, StreamExt};
use std::sync::Arc;
use tokio::sync::broadcast;
use tracing::{error, info, warn};

use crate::auth;
use crate::config::Config;
use crate::game_state::GameStateManager;
use crate::models::{
    ClientMessage, GameStateUpdate, PlayerGameState, RoomPlayer,
    ServerMessage,
};

#[derive(Debug, serde::Deserialize)]
pub struct WsQuery {
    pub token: String,
}

/// WebSocket upgrade handler
pub async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(query): Query<WsQuery>,
    State((config, game_state)): State<(Config, Arc<GameStateManager>)>,
) -> impl IntoResponse {
    // Verify JWT token
    match auth::verify_jwt(&query.token, &config.jwt_secret) {
        Ok(claims) => {
            let player_id = format!("player_{}", claims.sub);
            let player_name = claims.name;
            info!("WebSocket connection authorized for player: {}", player_id);
            ws.on_upgrade(move |socket| handle_socket(socket, player_id, player_name, game_state))
        }
        Err(e) => {
            error!("WebSocket auth failed: {}", e);
            ws.on_upgrade(|socket| async {
                let (mut sender, _) = socket.split();
                let error_msg = ServerMessage::Error {
                    code: 401,
                    message: "Unauthorized".to_string(),
                };
                let _ = sender
                    .send(Message::Text(serde_json::to_string(&error_msg).unwrap()))
                    .await;
            })
        }
    }
}

/// Handle individual WebSocket connection
async fn handle_socket(
    socket: WebSocket,
    player_id: String,
    player_name: String,
    game_state: Arc<GameStateManager>,
) {
    let (mut sender, mut receiver) = socket.split();

    // Track current room
    let mut current_room_id: Option<String> = None;
    let mut broadcast_rx: Option<broadcast::Receiver<ServerMessage>> = None;

    info!("Player {} connected via WebSocket", player_id);

    loop {
        tokio::select! {
            // Handle incoming messages from client
            Some(msg) = receiver.next() => {
                match msg {
                    Ok(Message::Text(text)) => {
                        match serde_json::from_str::<ClientMessage>(&text) {
                            Ok(client_msg) => {
                                match handle_client_message(
                                    &client_msg,
                                    &player_id,
                                    &player_name,
                                    &game_state,
                                    &mut current_room_id,
                                    &mut broadcast_rx,
                                )
                                .await
                                {
                                    Ok(Some(response)) => {
                                        let json = serde_json::to_string(&response).unwrap();
                                        if sender.send(Message::Text(json)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(error_msg) => {
                                        let json = serde_json::to_string(&error_msg).unwrap();
                                        if sender.send(Message::Text(json)).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                warn!("Failed to parse client message: {}", e);
                                let error = ServerMessage::Error {
                                    code: 400,
                                    message: "Invalid message format".to_string(),
                                };
                                let json = serde_json::to_string(&error).unwrap();
                                let _ = sender.send(Message::Text(json)).await;
                            }
                        }
                    }
                    Ok(Message::Close(_)) => {
                        info!("Player {} disconnected", player_id);
                        break;
                    }
                    Err(e) => {
                        error!("WebSocket error for player {}: {}", player_id, e);
                        break;
                    }
                    _ => {}
                }
            }

            // Handle broadcast messages from room
            Some(broadcast_msg) = async {
                if let Some(ref mut rx) = broadcast_rx {
                    rx.recv().await.ok()
                } else {
                    None
                }
            } => {
                let json = serde_json::to_string(&broadcast_msg).unwrap();
                if sender.send(Message::Text(json)).await.is_err() {
                    break;
                }
            }
        }
    }

    // Cleanup on disconnect
    if let Some(room_id) = current_room_id {
        game_state.leave_room(&room_id, &player_id);
        info!("Player {} removed from room {} on disconnect", player_id, room_id);
    }
}

/// Handle a client message and return optional response
async fn handle_client_message(
    msg: &ClientMessage,
    player_id: &str,
    player_name: &str,
    game_state: &Arc<GameStateManager>,
    current_room_id: &mut Option<String>,
    broadcast_rx: &mut Option<broadcast::Receiver<ServerMessage>>,
) -> Result<Option<ServerMessage>, ServerMessage> {
    match msg {
        ClientMessage::JoinRoom { room_id, player } => {
            // Verify player ID matches
            if player.id != player_id {
                return Err(ServerMessage::Error {
                    code: 403,
                    message: "Player ID mismatch".to_string(),
                });
            }

            // Check room exists
            let room = game_state.get_room(room_id).ok_or(ServerMessage::Error {
                code: 404,
                message: "Room not found".to_string(),
            })?;

            // Check room is not full
            if room.is_full() {
                return Err(ServerMessage::Error {
                    code: 400,
                    message: "Room is full".to_string(),
                });
            }

            // Join room
            let room_player = RoomPlayer::new(player_id.to_string(), player_name.to_string(), false);
            game_state.join_room(room_id, room_player);

            // Subscribe to room broadcasts
            if let Some(tx) = game_state.get_room_broadcast(room_id) {
                *broadcast_rx = Some(tx.subscribe());
            }

            *current_room_id = Some(room_id.clone());

            // Return updated room
            let updated_room = game_state.get_room(room_id).unwrap();
            Ok(Some(ServerMessage::RoomUpdate { room: updated_room }))
        }

        ClientMessage::LeaveRoom {
            room_id,
            player_id: msg_player_id,
        } => {
            if msg_player_id != player_id {
                return Err(ServerMessage::Error {
                    code: 403,
                    message: "Player ID mismatch".to_string(),
                });
            }

            game_state.leave_room(room_id, player_id);
            *current_room_id = None;
            *broadcast_rx = None;

            Ok(None)
        }

        ClientMessage::PlayerReady {
            room_id,
            player_id: msg_player_id,
            is_ready,
        } => {
            if msg_player_id != player_id {
                return Err(ServerMessage::Error {
                    code: 403,
                    message: "Player ID mismatch".to_string(),
                });
            }

            game_state.set_player_ready(room_id, player_id, *is_ready);
            Ok(None) // Broadcast handles notification
        }

        ClientMessage::PlayerInput {
            room_id,
            player_id: msg_player_id,
            input_x,
            input_y,
            action,
            timestamp: _,
        } => {
            if msg_player_id != player_id {
                return Ok(None); // Silently ignore
            }

            // Update player position (simplified - real impl would use physics)
            game_state.update_player_position(room_id, player_id, *input_x, *input_y);

            // Handle action
            if *action == 1 {
                // Use ability - could trigger game events
            }

            Ok(None)
        }

        ClientMessage::Chat {
            room_id,
            player_id: msg_player_id,
            player_name: msg_player_name,
            message,
        } => {
            if msg_player_id != player_id {
                return Err(ServerMessage::Error {
                    code: 403,
                    message: "Player ID mismatch".to_string(),
                });
            }

            // Validate message
            if message.len() > 500 {
                return Err(ServerMessage::Error {
                    code: 400,
                    message: "Message too long".to_string(),
                });
            }

            // Broadcast chat message
            if let Some(tx) = game_state.get_room_broadcast(room_id) {
                let chat_msg = ServerMessage::Chat {
                    room_id: room_id.clone(),
                    player_id: player_id.to_string(),
                    player_name: msg_player_name.clone(),
                    message: message.clone(),
                    timestamp: Utc::now().timestamp_millis(),
                };
                let _ = tx.send(chat_msg);
            }

            Ok(None)
        }
    }
}

/// Background task: Game state broadcast loop (20Hz)
pub async fn game_loop(game_state: Arc<GameStateManager>) {
    let mut interval = tokio::time::interval(tokio::time::Duration::from_millis(50));

    loop {
        interval.tick().await;

        // For each active room, broadcast game state
        for room_ref in game_state.rooms.iter() {
            let room = room_ref.value();

            // Only broadcast for in-progress games
            if room.status != crate::models::RoomStatus::InProgress {
                continue;
            }

            // Build player states
            let players: Vec<PlayerGameState> = room
                .players
                .iter()
                .map(|p| PlayerGameState {
                    player_id: p.id.clone(),
                    position_x: p.position_x,
                    position_y: p.position_y,
                    velocity_x: 0.0,
                    velocity_y: 0.0,
                    rotation: 0.0,
                    health: 100,
                    score: p.score,
                    is_alive: true,
                    active_ability: 0,
                })
                .collect();

            let state_update = GameStateUpdate {
                room_id: room.id.clone(),
                timestamp: Utc::now().timestamp_millis(),
                players,
                game_objects: vec![],
                events: vec![],
            };

            // Broadcast to room
            if let Some(tx) = game_state.room_broadcasts.get(&room.id) {
                let _ = tx.send(ServerMessage::GameStateUpdate { state: state_update });
            }
        }
    }
}

/// Background task: Matchmaking processing loop
pub async fn matchmaking_loop(game_state: Arc<GameStateManager>) {
    let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(5));

    loop {
        interval.tick().await;
        game_state.process_matchmaking();
    }
}

/// Background task: Cleanup loop
pub async fn cleanup_loop(game_state: Arc<GameStateManager>) {
    let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(60));

    loop {
        interval.tick().await;
        game_state.cleanup();
    }
}
