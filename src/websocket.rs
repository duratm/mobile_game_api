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
use serde::Serialize;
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
            ability_pressed,
            sequence_number,
            timestamp,
            // Legacy v1 fields
            position_x,
            position_y,
            rotation,
            velocity_x,
            velocity_y,
            action,
            is_ability_active,
            active_upgrade_id,
            skin_id,
        } => {
            if msg_player_id != player_id {
                return Ok(None); // Silently ignore
            }
            // Check if this room has a server-authoritative game instance (v2)
            if game_state.has_game_instance(room_id) {

                // V2: Send input to server game instance
                let input = crate::server_game::PlayerInput {
                    room_id: room_id.clone(),
                    player_id: player_id.to_string(),
                    input_x: *input_x,
                    input_y: *input_y,
                    ability_pressed: *ability_pressed,
                    sequence_number: *sequence_number,
                    timestamp: *timestamp,
                };
                game_state.add_player_input(room_id, input).await;
            } else if let Some(px) = position_x {
                // V1 fallback: Update player position directly
                game_state.update_player_state(
                    room_id,
                    player_id,
                    *px,
                    position_y.unwrap_or(0.0),
                    rotation.unwrap_or(0.0),
                    velocity_x.unwrap_or(0.0),
                    velocity_y.unwrap_or(0.0),
                    action.unwrap_or(0),
                    is_ability_active.unwrap_or(false),
                    active_upgrade_id.unwrap_or(0),
                    skin_id.unwrap_or(0),
                );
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
/// Handles both v1 (client-authoritative) and v2 (server-authoritative) games
pub async fn game_loop(game_state: Arc<GameStateManager>) {
    let mut interval = tokio::time::interval(tokio::time::Duration::from_millis(50));
    let dt = 0.05; // 50ms = 20Hz

    loop {
        interval.tick().await;

        // Collect room IDs to process
        let room_ids: Vec<String> = game_state.rooms.iter()
            .filter(|r| r.status == crate::models::RoomStatus::InProgress)
            .map(|r| r.id.clone())
            .collect();

        for room_id in room_ids {
            // Check if this room has a v2 game instance
            if let Some(game_instance) = game_state.get_game_instance(&room_id) {
                // V2: Server-authoritative game loop
                let mut game = game_instance.write().await;
                game.update(dt);

                let state = game.get_state(false); // Don't include full map on updates
                let is_finished = game.status == crate::server_game::GameStatus::Finished;

                // Broadcast state update
                if let Some(tx) = game_state.room_broadcasts.get(&room_id) {
                    // Send as v2 format using a custom JSON message
                    let msg = ServerMessage::GameStateUpdateV2{ state: state.clone() };
                    if state.map_changes.len() > 0 {
                        info!("sending game state update cell: {:?}",  serde_json::to_string(&msg));
                    }
                   let _ = tx.send(ServerMessage::GameStateUpdateV2{ state });
                    // let _ = tx.send(ServerMessage::Error {
                    //     code: 0,
                    //     message: msg.to_string()
                    // });
                }


                // Handle game over
                if is_finished {
                    let winner = game.get_winner();
                    let final_scores = game.get_final_scores();
                    drop(game); // Release lock before modifying state

                    // Update room status
                    if let Some(mut room) = game_state.rooms.get_mut(&room_id) {
                        room.status = crate::models::RoomStatus::Finished;
                    }

                    // Broadcast game over
                    if let Some(tx) = game_state.room_broadcasts.get(&room_id) {
                        let _ = tx.send(ServerMessage::GameEnded {
                            room_id: room_id.clone(),
                            winner_id: winner,
                            final_scores: final_scores.iter()
                                .map(|s| (s.player_id.clone(), s.score))
                                .collect(),
                        });
                    }

                    // Clean up game instance
                    game_state.remove_game_instance(&room_id);
                }
            } else {
                // V1: Legacy client-authoritative mode
                if let Some(room) = game_state.get_room(&room_id) {
                    let players: Vec<PlayerGameState> = room
                        .players
                        .iter()
                        .map(|p| {
                            let extended = game_state.get_player_extended_state(&room.id, &p.id);
                            PlayerGameState {
                                player_id: p.id.clone(),
                                position_x: p.position_x,
                                position_y: p.position_y,
                                velocity_x: extended.as_ref().map(|e| e.velocity_x).unwrap_or(0.0),
                                velocity_y: extended.as_ref().map(|e| e.velocity_y).unwrap_or(0.0),
                                rotation: extended.as_ref().map(|e| e.rotation).unwrap_or(0.0),
                                health: 100,
                                score: p.score,
                                is_alive: true,
                                active_ability: extended.as_ref().map(|e| e.action).unwrap_or(0),
                                is_ability_active: extended.as_ref().map(|e| e.is_ability_active).unwrap_or(false),
                                active_upgrade_id: extended.as_ref().map(|e| e.active_upgrade_id).unwrap_or(p.upgrade_id),
                                skin_id: extended.as_ref().map(|e| e.skin_id).unwrap_or(p.skin_id),
                            }
                        })
                        .collect();

                    let state_update = GameStateUpdate {
                        room_id: room.id.clone(),
                        timestamp: Utc::now().timestamp_millis(),
                        players,
                        game_objects: vec![],
                        events: vec![],
                    };

                    if let Some(tx) = game_state.room_broadcasts.get(&room.id) {
                        let _ = tx.send(ServerMessage::GameStateUpdate { state: state_update });
                    }
                }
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
