use chrono::Utc;
use dashmap::DashMap;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::models::{
    GameMode, GameRoom, MatchmakingResponse, MatchmakingStatus, RoomPlayer, RoomStatus,
    RoomSettings, ServerMessage,
};

/// Entry in the matchmaking queue
#[derive(Debug, Clone)]
pub struct QueueEntry {
    pub player_id: String,
    pub player_name: String,
    pub game_mode: GameMode,
    pub skill_rating: i32,
    pub joined_at: i64,
}

/// Manages all game state for multiplayer
pub struct GameStateManager {
    /// Active rooms indexed by room_id
    pub rooms: DashMap<String, GameRoom>,
    /// Matchmaking queue entries indexed by player_id
    pub queue: DashMap<String, QueueEntry>,
    /// Matched players (player_id -> room_id)
    pub matched: DashMap<String, String>,
    /// Broadcast channel for WebSocket messages per room
    pub room_broadcasts: DashMap<String, broadcast::Sender<ServerMessage>>,
}

impl GameStateManager {
    pub fn new() -> Self {
        Self {
            rooms: DashMap::new(),
            queue: DashMap::new(),
            matched: DashMap::new(),
            room_broadcasts: DashMap::new(),
        }
    }

    // ============================================
    // Room Management
    // ============================================

    pub fn create_room(&self, room: GameRoom) {
        let room_id = room.id.clone();
        let (tx, _) = broadcast::channel(100);
        self.room_broadcasts.insert(room_id.clone(), tx);
        self.rooms.insert(room_id, room);
    }

    pub fn get_room(&self, room_id: &str) -> Option<GameRoom> {
        self.rooms.get(room_id).map(|r| r.clone())
    }

    pub fn list_rooms(&self) -> Vec<GameRoom> {
        self.rooms.iter().map(|r| r.value().clone()).collect()
    }

    pub fn join_room(&self, room_id: &str, player: RoomPlayer) -> Option<GameRoom> {
        let mut room = self.rooms.get_mut(room_id)?;
        if room.add_player(player.clone()) {
            // Broadcast player joined
            if let Some(tx) = self.room_broadcasts.get(room_id) {
                let _ = tx.send(ServerMessage::PlayerJoined {
                    room_id: room_id.to_string(),
                    player,
                });
            }
            Some(room.clone())
        } else {
            None
        }
    }

    pub fn leave_room(&self, room_id: &str, player_id: &str) -> Option<GameRoom> {
        let mut room = self.rooms.get_mut(room_id)?;

        if room.remove_player(player_id) {
            // Broadcast player left
            if let Some(tx) = self.room_broadcasts.get(room_id) {
                let _ = tx.send(ServerMessage::PlayerLeft {
                    room_id: room_id.to_string(),
                    player_id: player_id.to_string(),
                });
            }

            // If room is empty, delete it
            if room.is_empty() {
                drop(room);
                self.delete_room(room_id);
                return None;
            }

            // If the host left, assign new host
            if room.host_id == player_id {
                room.set_new_host();
            }

            Some(room.clone())
        } else {
            None
        }
    }

    pub fn set_player_ready(&self, room_id: &str, player_id: &str, ready: bool) -> Option<GameRoom> {
        let mut room = self.rooms.get_mut(room_id)?;

        for player in room.players.iter_mut() {
            if player.id == player_id {
                player.is_ready = ready;
                break;
            }
        }

        // Broadcast ready status
        if let Some(tx) = self.room_broadcasts.get(room_id) {
            let _ = tx.send(ServerMessage::PlayerReady {
                room_id: room_id.to_string(),
                player_id: player_id.to_string(),
                is_ready: ready,
            });
        }

        Some(room.clone())
    }

    pub fn start_game(&self, room_id: &str) -> Option<GameRoom> {
        let mut room = self.rooms.get_mut(room_id)?;
        room.status = RoomStatus::Starting;

        // Broadcast game starting
        if let Some(tx) = self.room_broadcasts.get(room_id) {
            let _ = tx.send(ServerMessage::GameStarting {
                room_id: room_id.to_string(),
                countdown: 3,
            });
        }

        // After a short delay, set to in progress (in real impl this would be async)
        room.status = RoomStatus::InProgress;

        if let Some(tx) = self.room_broadcasts.get(room_id) {
            let _ = tx.send(ServerMessage::GameStarted {
                room_id: room_id.to_string(),
            });
        }

        Some(room.clone())
    }

    pub fn end_game(&self, room_id: &str, winner_id: Option<String>) -> Option<GameRoom> {
        let mut room = self.rooms.get_mut(room_id)?;
        room.status = RoomStatus::Finished;

        let final_scores: Vec<(String, i32)> = room
            .players
            .iter()
            .map(|p| (p.id.clone(), p.score))
            .collect();

        if let Some(tx) = self.room_broadcasts.get(room_id) {
            let _ = tx.send(ServerMessage::GameEnded {
                room_id: room_id.to_string(),
                winner_id,
                final_scores,
            });
        }

        Some(room.clone())
    }

    pub fn delete_room(&self, room_id: &str) {
        self.rooms.remove(room_id);
        self.room_broadcasts.remove(room_id);
    }

    pub fn get_room_broadcast(&self, room_id: &str) -> Option<broadcast::Sender<ServerMessage>> {
        self.room_broadcasts.get(room_id).map(|tx| tx.clone())
    }

    pub fn update_player_position(
        &self,
        room_id: &str,
        player_id: &str,
        x: f64,
        y: f64,
    ) -> bool {
        if let Some(mut room) = self.rooms.get_mut(room_id) {
            for player in room.players.iter_mut() {
                if player.id == player_id {
                    player.position_x = x;
                    player.position_y = y;
                    return true;
                }
            }
        }
        false
    }

    pub fn update_player_score(&self, room_id: &str, player_id: &str, score_delta: i32) -> bool {
        if let Some(mut room) = self.rooms.get_mut(room_id) {
            for player in room.players.iter_mut() {
                if player.id == player_id {
                    player.score += score_delta;
                    return true;
                }
            }
        }
        false
    }

    // ============================================
    // Matchmaking
    // ============================================

    pub fn join_queue(
        &self,
        player_id: String,
        player_name: String,
        game_mode: GameMode,
        skill_rating: i32,
    ) -> (i32, i32) {
        let entry = QueueEntry {
            player_id: player_id.clone(),
            player_name,
            game_mode,
            skill_rating,
            joined_at: Utc::now().timestamp(),
        };

        self.queue.insert(player_id, entry);

        // Calculate queue position and estimated wait
        let queue_position = self.queue.len() as i32;
        let estimated_wait = 30; // Base estimate

        (queue_position, estimated_wait)
    }

    pub fn leave_queue(&self, player_id: &str) {
        self.queue.remove(player_id);
        self.matched.remove(player_id);
    }

    pub fn get_queue_status(&self, player_id: &str) -> MatchmakingResponse {
        // Check if matched
        if let Some(room_id) = self.matched.get(player_id) {
            if let Some(room) = self.get_room(&room_id) {
                return MatchmakingResponse {
                    status: MatchmakingStatus::Found,
                    room: Some(room),
                    estimated_wait_time: 0,
                    queue_position: 0,
                };
            }
        }

        // Check if in queue
        if let Some(entry) = self.queue.get(player_id) {
            let position = self
                .queue
                .iter()
                .filter(|e| e.joined_at <= entry.joined_at)
                .count() as i32;

            let wait_time = (Utc::now().timestamp() - entry.joined_at) as i32;
            let estimated_remaining = (30 - wait_time).max(5);

            return MatchmakingResponse {
                status: MatchmakingStatus::Searching,
                room: None,
                estimated_wait_time: estimated_remaining,
                queue_position: position,
            };
        }

        // Not in queue
        MatchmakingResponse {
            status: MatchmakingStatus::Cancelled,
            room: None,
            estimated_wait_time: 0,
            queue_position: 0,
        }
    }

    /// Run matchmaking logic - finds compatible players and creates rooms
    pub fn process_matchmaking(&self) {
        // Group players by game mode
        let mut mode_queues: std::collections::HashMap<GameMode, Vec<QueueEntry>> =
            std::collections::HashMap::new();

        for entry in self.queue.iter() {
            mode_queues
                .entry(entry.game_mode)
                .or_default()
                .push(entry.clone());
        }

        // For each mode, try to match players
        for (game_mode, mut players) in mode_queues {
            // Sort by skill rating
            players.sort_by_key(|p| p.skill_rating);

            // Try to create matches (minimum 2 players)
            while players.len() >= 2 {
                // Take players with similar skill ratings (within 200 points)
                let first = players.remove(0);
                let mut matched_players = vec![first.clone()];

                let mut i = 0;
                while i < players.len() && matched_players.len() < 4 {
                    if (players[i].skill_rating - first.skill_rating).abs() <= 200 {
                        matched_players.push(players.remove(i));
                    } else {
                        i += 1;
                    }
                }

                if matched_players.len() >= 2 {
                    // Create a room for these players
                    let room_id = format!("room_{}", uuid::Uuid::new_v4());
                    let host = &matched_players[0];

                    let mut room = GameRoom::new(
                        room_id.clone(),
                        format!("Matchmade - {}", game_mode),
                        host.player_id.clone(),
                        host.player_name.clone(),
                        matched_players.len() as i32,
                        game_mode,
                        RoomSettings::default(),
                    );

                    // Add other players
                    for player in matched_players.iter().skip(1) {
                        let room_player = RoomPlayer::new(
                            player.player_id.clone(),
                            player.player_name.clone(),
                            false,
                        );
                        room.add_player(room_player);
                    }

                    self.create_room(room);

                    // Remove players from queue and mark as matched
                    for player in &matched_players {
                        self.queue.remove(&player.player_id);
                        self.matched.insert(player.player_id.clone(), room_id.clone());
                    }
                } else {
                    // Put the player back if we couldn't form a match
                    players.insert(0, first);
                    break;
                }
            }
        }
    }

    // ============================================
    // Cleanup
    // ============================================

    /// Clean up empty rooms and timed-out queue entries
    pub fn cleanup(&self) {
        let now = Utc::now().timestamp();
        const QUEUE_TIMEOUT_SECS: i64 = 120;

        // Remove timed-out queue entries
        let timed_out: Vec<String> = self
            .queue
            .iter()
            .filter(|e| now - e.joined_at > QUEUE_TIMEOUT_SECS)
            .map(|e| e.player_id.clone())
            .collect();

        for player_id in timed_out {
            self.queue.remove(&player_id);
        }

        // Remove empty or finished rooms
        let empty_rooms: Vec<String> = self
            .rooms
            .iter()
            .filter(|r| r.is_empty() || r.status == RoomStatus::Finished)
            .map(|r| r.id.clone())
            .collect();

        for room_id in empty_rooms {
            self.delete_room(&room_id);
        }
    }
}

impl Default for GameStateManager {
    fn default() -> Self {
        Self::new()
    }
}

