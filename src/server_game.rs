//! Server-Authoritative Game Logic
//!
//! This module implements the server-side game loop, physics, collision detection,
//! enemy AI, and map generation for the multiplayer game.

use chrono::Utc;
use rand::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use crate::models::AuthoritativeGameState;
// ============================================
// Map Types
// ============================================

/// Cell types in the map
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellType {
    Empty = 0,
    Wall = 1,
    Portal = 2,
    Coin = 3,
    RedPortal = 4,
}

impl From<i32> for CellType {
    fn from(value: i32) -> Self {
        match value {
            0 => CellType::Empty,
            1 => CellType::Wall,
            2 => CellType::Portal,
            3 => CellType::Coin,
            4 => CellType::RedPortal,
            _ => CellType::Empty,
        }
    }
}

/// A single cell in the map
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MapCell {
    pub x: i32,
    pub y: i32,
    pub r#type: i32,
}

/// Spawn point for players
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SpawnPoint {
    pub x: f64,
    pub y: f64,
}

/// Full map state sent to clients at game start
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MapState {
    pub width: i32,
    pub height: i32,
    pub seed: i64,
    pub cells: Vec<MapCell>,
    pub spawn_points: Vec<SpawnPoint>,
}

// ============================================
// Game Entity States
// ============================================

/// Server-authoritative player state
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ServerPlayerState {
    pub player_id: String,
    pub position_x: f64,
    pub position_y: f64,
    pub rotation: f64,
    pub velocity_x: f64,
    pub velocity_y: f64,
    pub health: i32,
    pub max_health: i32,
    pub score: i32,
    pub coins: i32,
    pub is_alive: bool,
    pub active_upgrade_id: i32,
    pub is_ability_active: bool,
    pub ability_cooldown: f64,
    pub skin_id: i32,
    pub color_r: f32,
    pub color_g: f32,
    pub color_b: f32,
    pub color_a: f32,
    // Internal state (not serialized)
    #[serde(skip)]
    pub input_x: f64,
    #[serde(skip)]
    pub input_y: f64,
    #[serde(skip)]
    pub ability_pressed: bool,
    #[serde(skip)]
    pub last_damage_time: f64,
    #[serde(skip)]
    pub respawn_timer: f64,
}

impl ServerPlayerState {
    pub fn new(player_id: String, spawn_x: f64, spawn_y: f64, skin_id: i32, upgrade_id: i32) -> Self {
        // Assign a random color based on player ID hash
        let hash = player_id.bytes().fold(0u32, |acc, b| acc.wrapping_add(b as u32));
        let hue = (hash % 360) as f32;
        let (r, g, b) = hsv_to_rgb(hue, 0.8, 1.0);

        Self {
            player_id,
            position_x: spawn_x,
            position_y: spawn_y,
            rotation: 0.0,
            velocity_x: 0.0,
            velocity_y: 0.0,
            health: 100,
            max_health: 100,
            score: 0,
            coins: 0,
            is_alive: true,
            active_upgrade_id: upgrade_id,
            is_ability_active: false,
            ability_cooldown: 0.0,
            skin_id,
            color_r: r,
            color_g: g,
            color_b: b,
            color_a: 1.0,
            input_x: 0.0,
            input_y: 0.0,
            ability_pressed: false,
            last_damage_time: 0.0,
            respawn_timer: 0.0,
        }
    }
}

/// Server-controlled enemy state
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ServerEnemyState {
    pub id: String,
    pub position_x: f64,
    pub position_y: f64,
    pub rotation: f64,
    pub health: f64,
    pub max_health: f64,
    pub is_active: bool,
    pub is_boss: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_player_id: Option<String>,
    #[serde(skip)]
    pub last_attack_time: f64,
}

impl ServerEnemyState {
    pub fn new(id: String, x: f64, y: f64, is_boss: bool) -> Self {
        Self {
            id,
            position_x: x,
            position_y: y,
            rotation: 0.0,
            health: if is_boss { 5.0 } else { 1.0 },
            max_health: if is_boss { 5.0 } else { 1.0 },
            is_active: true,
            is_boss,
            target_player_id: None,
            last_attack_time: 0.0,
        }
    }
}

/// Server-controlled projectile state
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ServerProjectileState {
    pub id: String,
    pub owner_id: String,
    pub position_x: f64,
    pub position_y: f64,
    pub velocity_x: f64,
    pub velocity_y: f64,
    pub is_active: bool,
}

impl ServerProjectileState {
    pub fn new(id: String, owner_id: String, x: f64, y: f64, vx: f64, vy: f64) -> Self {
        Self {
            id,
            owner_id,
            position_x: x,
            position_y: y,
            velocity_x: vx,
            velocity_y: vy,
            is_active: true,
        }
    }
}

// ============================================
// Game Events
// ============================================

/// Server-generated game event
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ServerGameEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub tick: u64,
    pub data: HashMap<String, serde_json::Value>,
}

impl ServerGameEvent {
    pub fn new(event_type: &str, tick: u64) -> Self {
        Self {
            id: format!("evt_{}", uuid::Uuid::new_v4()),
            event_type: event_type.to_string(),
            tick,
            data: HashMap::new(),
        }
    }

    pub fn with_data(mut self, key: &str, value: impl Into<serde_json::Value>) -> Self {
        self.data.insert(key.to_string(), value.into());
        self
    }
}

// ============================================
// Game Status
// ============================================

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GameStatus {
    Playing,
    Paused,
    Finished,
}

// ============================================
// Player Input (from client)
// ============================================

/// Input message from client - the ONLY thing clients send during gameplay
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlayerInput {
    pub room_id: String,
    pub player_id: String,
    pub input_x: f64,
    pub input_y: f64,
    pub ability_pressed: bool,
    #[serde(default)]
    pub sequence_number: u32,
    pub timestamp: i64,
}

// ============================================
// Room Settings (v2)
// ============================================

/// Enhanced room settings for server-authoritative mode
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ServerRoomSettings {
    pub is_private: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    pub time_limit: i32,
    pub score_limit: i32,
    pub map_width: i32,
    pub map_height: i32,
    pub enemy_count: i32,
    pub coin_count: i32,
    pub enable_boss: bool,
    pub tick_rate: i32,
}

impl Default for ServerRoomSettings {
    fn default() -> Self {
        Self {
            is_private: false,
            password: None,
            time_limit: 300,
            score_limit: 100,
            map_width: 40,
            map_height: 40,
            enemy_count: 5,
            coin_count: 20,
            enable_boss: false,
            tick_rate: 20,
        }
    }
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FinalScore {
    pub player_id: String,
    pub score: i32,
    pub kills: i32,
    pub deaths: i32,
}

// ============================================
// Map Generation
// ============================================

pub fn generate_map(width: i32, height: i32, seed: i64, coin_count: i32) -> MapState {
    let mut rng = StdRng::seed_from_u64(seed as u64);
    let mut cells = Vec::new();

    // Create border walls
    for x in 0..width {
        for y in 0..height {
            let is_border = x == 0 || x == width - 1 || y == 0 || y == height - 1;
            if is_border {
                cells.push(MapCell {
                    x,
                    y,
                    r#type: CellType::Wall as i32,
                });
            }
        }
    }

    // Generate internal walls using maze-like algorithm
    for x in 2..width - 2 {
        for y in 2..height - 2 {
            // Create some random walls (about 20% density)
            if rng.gen::<f64>() < 0.20 {
                // Avoid placing walls in a 3x3 area around spawn points
                let near_spawn = is_near_spawn_point(x, y, width, height);
                if !near_spawn {
                    cells.push(MapCell {
                        x,
                        y,
                        r#type: CellType::Wall as i32,
                    });
                }
            }
        }
    }

    // Place coins
    let mut coins_placed = 0;
    while coins_placed < coin_count {
        let x = rng.gen_range(2..width - 2);
        let y = rng.gen_range(2..height - 2);

        // Check if cell is empty
        if !cells.iter().any(|c| c.x == x && c.y == y) {
            cells.push(MapCell {
                x,
                y,
                r#type: CellType::Coin as i32,
            });
            coins_placed += 1;
        }
    }

    // Place portals (2 pairs)
    let portal_positions = [
        (5, 5), (width - 6, height - 6),
        (5, height - 6), (width - 6, 5),
    ];
    for (x, y) in portal_positions.iter() {
        if !cells.iter().any(|c| c.x == *x && c.y == *y) {
            cells.push(MapCell {
                x: *x,
                y: *y,
                r#type: CellType::Portal as i32,
            });
        }
    }

    // Generate spawn points
    let spawn_points = vec![
        SpawnPoint { x: (width / 2) as f64 + 0.5, y: (height / 2) as f64 + 0.5 },
        SpawnPoint { x: 3.5, y: 3.5 },
        SpawnPoint { x: (width - 4) as f64 + 0.5, y: (height - 4) as f64 + 0.5 },
        SpawnPoint { x: 3.5, y: (height - 4) as f64 + 0.5 },
        SpawnPoint { x: (width - 4) as f64 + 0.5, y: 3.5 },
    ];

    MapState {
        width,
        height,
        seed,
        cells,
        spawn_points,
    }
}

fn is_near_spawn_point(x: i32, y: i32, width: i32, height: i32) -> bool {
    let spawn_areas = [
        (width / 2, height / 2),
        (3, 3),
        (width - 4, height - 4),
        (3, height - 4),
        (width - 4, 3),
    ];

    for (sx, sy) in spawn_areas.iter() {
        if (x - sx).abs() <= 2 && (y - sy).abs() <= 2 {
            return true;
        }
    }
    false
}

// ============================================
// Game Instance
// ============================================

/// A running game instance
pub struct GameInstance {
    pub room_id: String,
    pub settings: ServerRoomSettings,
    pub map: MapState,
    pub players: HashMap<String, ServerPlayerState>,
    pub enemies: Vec<ServerEnemyState>,
    pub projectiles: Vec<ServerProjectileState>,
    pub events: Vec<ServerGameEvent>,
    /// Map changes this tick (cells that were modified/removed)
    pub map_changes: Vec<MapCell>,
    pub tick: u64,
    pub game_time: f64,
    pub status: GameStatus,
    pub pending_inputs: Vec<PlayerInput>,
    next_projectile_id: u32,
    next_enemy_id: u32,
}

impl GameInstance {
    pub fn new(room_id: String, settings: ServerRoomSettings, player_infos: Vec<(String, i32, i32)>) -> Self {
        let seed = rand::thread_rng().gen::<i64>();
        let map = generate_map(
            settings.map_width,
            settings.map_height,
            seed,
            settings.coin_count,
        );

        let mut players = HashMap::new();
        for (i, (player_id, skin_id, upgrade_id)) in player_infos.iter().enumerate() {
            let spawn = &map.spawn_points[i % map.spawn_points.len()];
            let player = ServerPlayerState::new(
                player_id.clone(),
                spawn.x,
                spawn.y,
                *skin_id,
                *upgrade_id,
            );
            players.insert(player_id.clone(), player);
        }

        // Spawn enemies
        let mut enemies = Vec::new();
        let mut rng = rand::thread_rng();
        for i in 0..settings.enemy_count {
            let x = rng.gen_range(5.0..(settings.map_width - 5) as f64);
            let y = rng.gen_range(5.0..(settings.map_height - 5) as f64);
            let is_boss = settings.enable_boss && i == 0;
            enemies.push(ServerEnemyState::new(format!("enemy_{}", i), x, y, is_boss));
        }

        // Store values before moving settings
        let next_enemy_id = settings.enemy_count as u32;

        Self {
            room_id,
            settings,
            map,
            players,
            enemies,
            projectiles: Vec::new(),
            events: Vec::new(),
            map_changes: Vec::new(),
            tick: 0,
            game_time: 0.0,
            status: GameStatus::Playing,
            pending_inputs: Vec::new(),
            next_projectile_id: 0,
            next_enemy_id,
        }
    }

    pub fn add_input(&mut self, input: PlayerInput) {
        self.pending_inputs.push(input);
    }

    pub fn update(&mut self, dt: f64) {
        if self.status != GameStatus::Playing {
            return;
        }

        self.tick += 1;
        self.game_time += dt;
        self.events.clear();
        self.map_changes.clear();

        // 1. Process pending inputs
        self.process_inputs();

        // 2. Update player physics
        self.update_players(dt);

        // 3. Process abilities
        self.process_abilities(dt);

        // 4. Update enemies
        self.update_enemies(dt);

        // 5. Update projectiles
        self.update_projectiles(dt);

        // 6. Detect collisions
        self.detect_collisions();

        // 7. Check win conditions
        self.check_game_over();

        // 8. Respawn dead players
        self.handle_respawns(dt);
    }

    fn process_inputs(&mut self) {
        for input in self.pending_inputs.drain(..) {
            if let Some(player) = self.players.get_mut(&input.player_id) {
                player.input_x = input.input_x.clamp(-1.0, 1.0);
                player.input_y = input.input_y.clamp(-1.0, 1.0);
                player.ability_pressed = input.ability_pressed;
            }
        }
    }

    fn update_players(&mut self, dt: f64) {
        let speed = 5.0; // Units per second
        let map_width = self.map.width;
        let map_height = self.map.height;

        // Get wall positions for collision checking
        let walls: Vec<(i32, i32)> = self.map.cells.iter()
            .filter(|c| c.r#type == CellType::Wall as i32)
            .map(|c| (c.x, c.y))
            .collect();

        // First pass: update positions
        for player in self.players.values_mut() {
            if !player.is_alive {
                continue;
            }

            // Calculate velocity from input
            player.velocity_x = player.input_x * speed;
            player.velocity_y = player.input_y * speed;

            // Update rotation
            if player.input_x.abs() > 0.1 || player.input_y.abs() > 0.1 {
                player.rotation = (player.input_y * -1f64).atan2(player.input_x);
            }

            // Calculate new position
            let new_x = player.position_x + player.velocity_x * dt;
            let new_y = player.position_y + player.velocity_y * dt;

            // Check collision with walls
            let is_wall_at_new_x = walls.iter().any(|(wx, wy)| *wx == new_x as i32 && *wy == player.position_y as i32);
            let is_wall_at_new_y = walls.iter().any(|(wx, wy)| *wx == player.position_x as i32 && *wy == new_y as i32);

            if !is_wall_at_new_x {
                player.position_x = new_x;
            }
            if !is_wall_at_new_y {
                player.position_y = new_y;
            }

            // Clamp to map bounds
            player.position_x = player.position_x.clamp(0.5, (map_width - 1) as f64 - 0.5);
            player.position_y = player.position_y.clamp(0.5, (map_height - 1) as f64 - 0.5);
        }

        // Second pass: check coin collection and portal usage
        let player_ids: Vec<String> = self.players.keys().cloned().collect();
        for player_id in player_ids {
            self.check_coin_collection_for_player(&player_id);
            self.check_portal_usage_for_player(&player_id);
        }
    }

    fn check_coin_collection_for_player(&mut self, player_id: &str) {
        let (player_x, player_y, player_id_clone) = {
            let player = match self.players.get(player_id) {
                Some(p) if p.is_alive => p,
                _ => return,
            };
            (player.position_x as i32, player.position_y as i32, player.player_id.clone())
        };

        if let Some(idx) = self.map.cells.iter().position(|c| {
            c.r#type == CellType::Coin as i32
            && c.x == player_x
            && c.y == player_y
        }) {
            let cell = self.map.cells.remove(idx);

            // Track the removed coin as a map change (mark as Empty for clients)
            self.map_changes.push(MapCell {
                x: cell.x,
                y: cell.y,
                r#type: CellType::Empty as i32, // Coin becomes empty
            });

            if let Some(player) = self.players.get_mut(player_id) {
                player.coins += 1;
                player.score += 10;
            }

            let event = ServerGameEvent::new("COIN_COLLECTED", self.tick)
                .with_data("playerId", player_id_clone)
                .with_data("coinX", cell.x)
                .with_data("coinY", cell.y)
                .with_data("value", 10);
            self.events.push(event);
        }
    }

    fn check_portal_usage_for_player(&mut self, player_id: &str) {
        let (player_x, player_y) = {
            let player = match self.players.get(player_id) {
                Some(p) if p.is_alive => p,
                _ => return,
            };
            (player.position_x as i32, player.position_y as i32)
        };

        // Find portal at player position
        let portal_cells: Vec<_> = self.map.cells.iter()
            .filter(|c| c.r#type == CellType::Portal as i32)
            .cloned()
            .collect();

        if let Some(_current_portal) = portal_cells.iter().find(|c| c.x == player_x && c.y == player_y) {
            // Find a different portal as destination
            if let Some(dest) = portal_cells.iter().find(|p| p.x != player_x || p.y != player_y) {
                if let Some(player) = self.players.get_mut(player_id) {
                    let from_x = player.position_x;
                    let from_y = player.position_y;
                    player.position_x = dest.x as f64 + 1f64;
                    player.position_y = dest.y as f64 + 1f64;

                    let event = ServerGameEvent::new("PORTAL_USED", self.tick)
                        .with_data("playerId", player.player_id.clone())
                        .with_data("fromX", from_x)
                        .with_data("fromY", from_y)
                        .with_data("toX", player.position_x)
                        .with_data("toY", player.position_y);
                    self.events.push(event);
                }
            }
        }
    }

    fn process_abilities(&mut self, dt: f64) {
        let mut new_projectiles = Vec::new();
        let mut drill_requests: Vec<(i32, i32, String)> = Vec::new();
        let mut projectile_events: Vec<ServerGameEvent> = Vec::new();
        let tick = self.tick;
        let mut next_proj_id = self.next_projectile_id;

        for player in self.players.values_mut() {
            if !player.is_alive {
                continue;
            }

            // Update cooldown
            if player.ability_cooldown > 0.0 {
                player.ability_cooldown = (player.ability_cooldown - dt).max(0.0);
            }

            player.is_ability_active = player.ability_pressed && player.ability_cooldown <= 0.0;

            if player.is_ability_active {
                match player.active_upgrade_id {
                    1 => {
                        // Drill - destroy wall in front (queue for later)
                        let drill_x = player.position_x + player.rotation.cos() * 1.5;
                        let drill_y = player.position_y + player.rotation.sin() * 1.5;
                        drill_requests.push((drill_x as i32, drill_y as i32, player.player_id.clone()));
                        player.ability_cooldown = 0.5;
                    }
                    2 => {
                        // Gun - fire projectile
                        let proj_id = format!("proj_{}", next_proj_id);
                        next_proj_id += 1;

                        let speed = 15.0;
                        let proj = ServerProjectileState::new(
                            proj_id.clone(),
                            player.player_id.clone(),
                            player.position_x,
                            player.position_y,
                            player.rotation.cos() * speed,
                            player.rotation.sin() * speed,
                        );
                        new_projectiles.push(proj);

                        let event = ServerGameEvent::new("PROJECTILE_FIRED", tick)
                            .with_data("projectileId", proj_id)
                            .with_data("playerId", player.player_id.clone())
                            .with_data("x", player.position_x)
                            .with_data("y", player.position_y);
                        projectile_events.push(event);

                        player.ability_cooldown = 0.3;
                    }
                    _ => {}
                }
            }
        }

        self.next_projectile_id = next_proj_id;
        self.projectiles.extend(new_projectiles);
        self.events.extend(projectile_events);

        // Process drill requests
        for (x, y, player_id) in drill_requests {
            self.destroy_wall_at(x, y, &player_id);
        }
    }

    fn destroy_wall_at(&mut self, x: i32, y: i32, player_id: &str) {
        if let Some(idx) = self.map.cells.iter().position(|c| {
            c.r#type == CellType::Wall as i32 && c.x == x && c.y == y
        }) {
            // Don't destroy border walls
            if x > 0 && x < self.map.width - 1 && y > 0 && y < self.map.height - 1 {
                self.map.cells.remove(idx);

                // Track the removed wall as a map change (mark as Empty for clients)
                self.map_changes.push(MapCell {
                    x,
                    y,
                    r#type: CellType::Empty as i32, // Wall becomes empty
                });

                let event = ServerGameEvent::new("WALL_DESTROYED", self.tick)
                    .with_data("x", x)
                    .with_data("y", y)
                    .with_data("playerId", player_id.to_string());
                self.events.push(event);
            }
        }
    }

    fn update_enemies(&mut self, dt: f64) {
        let player_positions: Vec<(String, f64, f64, bool)> = self.players.values()
            .map(|p| (p.player_id.clone(), p.position_x, p.position_y, p.is_alive))
            .collect();

        // Cache wall positions to avoid borrowing self
        let walls: Vec<(i32, i32)> = self.map.cells.iter()
            .filter(|c| c.r#type == CellType::Wall as i32)
            .map(|c| (c.x, c.y))
            .collect();

        for enemy in &mut self.enemies {
            if !enemy.is_active {
                continue;
            }

            // Find nearest alive player
            let mut nearest: Option<(&str, f64)> = None;
            for (id, px, py, alive) in &player_positions {
                if !alive {
                    continue;
                }
                let dx = px - enemy.position_x;
                let dy = py - enemy.position_y;
                let dist = (dx * dx + dy * dy).sqrt();
                if nearest.is_none() || dist < nearest.unwrap().1 {
                    nearest = Some((id.as_str(), dist));
                }
            }

            if let Some((target_id, dist)) = nearest {
                enemy.target_player_id = Some(target_id.to_string());

                if let Some((_, px, py, _)) = player_positions.iter().find(|(id, _, _, _)| id == target_id) {
                    let dx = px - enemy.position_x;
                    let dy = py - enemy.position_y;

                    if dist > 0.5 {
                        let speed = if enemy.is_boss { 2.0 } else { 3.0 };
                        let vx = (dx / dist) * speed * dt;
                        let vy = (dy / dist) * speed * dt;

                        // Move with collision using cached walls
                        let new_x = enemy.position_x + vx;
                        let new_y = enemy.position_y + vy;

                        let is_wall_at_new_x = walls.iter().any(|(wx, wy)| *wx == new_x as i32 && *wy == enemy.position_y as i32);
                        let is_wall_at_new_y = walls.iter().any(|(wx, wy)| *wx == enemy.position_x as i32 && *wy == new_y as i32);

                        if !is_wall_at_new_x {
                            enemy.position_x = new_x;
                        }
                        if !is_wall_at_new_y {
                            enemy.position_y = new_y;
                        }

                        enemy.rotation = dy.atan2(dx);
                    }
                }
            }
        }
    }

    fn update_projectiles(&mut self, dt: f64) {
        // Cache wall positions and map dimensions
        let walls: Vec<(i32, i32)> = self.map.cells.iter()
            .filter(|c| c.r#type == CellType::Wall as i32)
            .map(|c| (c.x, c.y))
            .collect();
        let map_width = self.map.width as f64;
        let map_height = self.map.height as f64;

        for proj in &mut self.projectiles {
            if !proj.is_active {
                continue;
            }

            proj.position_x += proj.velocity_x * dt;
            proj.position_y += proj.velocity_y * dt;

            // Check wall collision using cached walls
            let cell_x = proj.position_x as i32;
            let cell_y = proj.position_y as i32;
            let hit_wall = walls.iter().any(|(wx, wy)| *wx == cell_x && *wy == cell_y);

            if hit_wall {
                proj.is_active = false;
            }

            // Check bounds
            if proj.position_x < 0.0 || proj.position_x > map_width
                || proj.position_y < 0.0 || proj.position_y > map_height {
                proj.is_active = false;
            }
        }

        // Remove inactive projectiles
        self.projectiles.retain(|p| p.is_active);
    }

    fn detect_collisions(&mut self) {
        const PROJECTILE_HIT_RADIUS: f64 = 0.8;
        const ENEMY_PLAYER_HIT_RADIUS: f64 = 0.7;
        const ENEMY_DAMAGE_COOLDOWN: f64 = 1.0;

        // Projectile vs Enemy
        for proj in &mut self.projectiles {
            if !proj.is_active {
                continue;
            }

            for enemy in &mut self.enemies {
                if !enemy.is_active {
                    continue;
                }

                let dx = proj.position_x - enemy.position_x;
                let dy = proj.position_y - enemy.position_y;
                let dist = (dx * dx + dy * dy).sqrt();

                if dist < PROJECTILE_HIT_RADIUS {
                    let damage = 0.5;
                    enemy.health -= damage;
                    proj.is_active = false;

                    let event = ServerGameEvent::new("ENEMY_DAMAGED", self.tick)
                        .with_data("enemyId", enemy.id.clone())
                        .with_data("damage", damage)
                        .with_data("playerId", proj.owner_id.clone());
                    self.events.push(event);

                    if enemy.health <= 0.0 {
                        enemy.is_active = false;

                        // Award points
                        let points = if enemy.is_boss { 100 } else { 25 };
                        if let Some(player) = self.players.get_mut(&proj.owner_id) {
                            player.score += points;
                        }

                        let event = ServerGameEvent::new("ENEMY_KILLED", self.tick)
                            .with_data("enemyId", enemy.id.clone())
                            .with_data("killerId", proj.owner_id.clone())
                            .with_data("points", points);
                        self.events.push(event);
                    }
                    break;
                }
            }
        }

        // Enemy vs Player
        let mut damage_events = Vec::new();

        for enemy in &self.enemies {
            if !enemy.is_active {
                continue;
            }

            for player in self.players.values_mut() {
                if !player.is_alive {
                    continue;
                }

                // Check damage cooldown
                if self.game_time - player.last_damage_time < ENEMY_DAMAGE_COOLDOWN {
                    continue;
                }

                let dx = enemy.position_x - player.position_x;
                let dy = enemy.position_y - player.position_y;
                let dist = (dx * dx + dy * dy).sqrt();

                if dist < ENEMY_PLAYER_HIT_RADIUS {
                    let damage = if enemy.is_boss { 25 } else { 10 };
                    player.health -= damage;
                    player.last_damage_time = self.game_time;

                    // Knockback
                    if dist > 0.1 {
                        player.position_x -= (dx / dist) * 1.0;
                        player.position_y -= (dy / dist) * 1.0;
                    }

                    damage_events.push((player.player_id.clone(), damage, enemy.id.clone()));

                    if player.health <= 0 {
                        player.is_alive = false;
                        player.respawn_timer = 3.0;
                    }
                }
            }
        }

        // Add damage events
        for (player_id, damage, enemy_id) in damage_events {
            let event = ServerGameEvent::new("PLAYER_DAMAGED", self.tick)
                .with_data("playerId", player_id.clone())
                .with_data("damage", damage)
                .with_data("sourceType", "enemy")
                .with_data("sourceId", enemy_id);
            self.events.push(event);

            if let Some(player) = self.players.get(&player_id) {
                if !player.is_alive {
                    let event = ServerGameEvent::new("PLAYER_DIED", self.tick)
                        .with_data("playerId", player_id)
                        .with_data("killerId", "enemy");
                    self.events.push(event);
                }
            }
        }
    }

    fn handle_respawns(&mut self, dt: f64) {
        let spawn_points = self.map.spawn_points.clone();

        for player in self.players.values_mut() {
            if !player.is_alive && player.respawn_timer > 0.0 {
                player.respawn_timer -= dt;

                if player.respawn_timer <= 0.0 {
                    // Respawn player
                    let spawn_idx = rand::thread_rng().gen_range(0..spawn_points.len());
                    let spawn = &spawn_points[spawn_idx];

                    player.position_x = spawn.x;
                    player.position_y = spawn.y;
                    player.health = player.max_health;
                    player.is_alive = true;
                    player.respawn_timer = 0.0;

                    let event = ServerGameEvent::new("PLAYER_RESPAWNED", self.tick)
                        .with_data("playerId", player.player_id.clone())
                        .with_data("spawnX", spawn.x)
                        .with_data("spawnY", spawn.y);
                    self.events.push(event);
                }
            }
        }
    }

    fn check_game_over(&mut self) {
        let time_remaining = self.settings.time_limit as f64 - self.game_time;

        // Check time limit
        if time_remaining <= 0.0 {
            self.status = GameStatus::Finished;
            return;
        }

        // Check score limit
        for player in self.players.values() {
            if player.score >= self.settings.score_limit {
                self.status = GameStatus::Finished;
                return;
            }
        }
    }

    fn is_wall_at(&self, x: f64, y: f64) -> bool {
        let cell_x = x as i32;
        let cell_y = y as i32;

        self.map.cells.iter().any(|c| {
            c.r#type == CellType::Wall as i32 && c.x == cell_x && c.y == cell_y
        })
    }

    pub fn get_state(&self, include_map: bool) -> AuthoritativeGameState {
        AuthoritativeGameState {
            room_id: self.room_id.clone(),
            timestamp: Utc::now().timestamp_millis(),
            tick: self.tick,
            game_time: self.game_time,
            time_remaining: (self.settings.time_limit as f64 - self.game_time).max(0.0),
            status: self.status,
            map: if include_map { Some(self.map.clone()) } else { None },
            map_changes: self.map_changes.clone(), // Include coin/wall changes this tick
            players: self.players.values().cloned().collect(),
            enemies: self.enemies.clone(),
            projectiles: self.projectiles.clone(),
            events: self.events.clone(),
        }
    }

    pub fn get_winner(&self) -> Option<String> {
        self.players.values()
            .max_by_key(|p| p.score)
            .map(|p| p.player_id.clone())
    }

    pub fn get_final_scores(&self) -> Vec<FinalScore> {
        self.players.values()
            .map(|p| FinalScore {
                player_id: p.player_id.clone(),
                score: p.score,
                kills: 0, // TODO: track kills
                deaths: 0, // TODO: track deaths
            })
            .collect()
    }
}

// ============================================
// Utility Functions
// ============================================

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;

    let (r, g, b) = match h as i32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

