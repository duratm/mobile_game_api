-- Players table (unified for solo and multiplayer)
CREATE TABLE IF NOT EXISTS players (
    id SERIAL PRIMARY KEY,
    google_id VARCHAR(255) UNIQUE,
    guest_id VARCHAR(255) UNIQUE,
    email VARCHAR(255),
    display_name VARCHAR(100) NOT NULL,
    auth_type VARCHAR(20) NOT NULL CHECK (auth_type IN ('google', 'guest')),
    coins INTEGER DEFAULT 0,
    multiplier INTEGER DEFAULT 1,
    owned_items INTEGER[] DEFAULT '{}',
    active_skin_id INTEGER DEFAULT 0,
    active_upgrade_id INTEGER DEFAULT 0,
    total_games_played INTEGER DEFAULT 0,
    total_wins INTEGER DEFAULT 0,
    total_losses INTEGER DEFAULT 0,
    high_score INTEGER DEFAULT 0,
    total_score BIGINT DEFAULT 0,
    skill_rating INTEGER DEFAULT 1000,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    last_login_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS rooms (
    id VARCHAR(50) PRIMARY KEY,
    name VARCHAR(100) NOT NULL,
    host_id INTEGER REFERENCES players(id),
    max_players INTEGER DEFAULT 4,
    status VARCHAR(20) DEFAULT 'WAITING',
    game_mode VARCHAR(30) DEFAULT 'FREE_FOR_ALL',
    is_private BOOLEAN DEFAULT FALSE,
    password_hash VARCHAR(255),
    time_limit INTEGER DEFAULT 300,
    score_limit INTEGER DEFAULT 100,
    map_id INTEGER DEFAULT 1,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS room_players (
    room_id VARCHAR(50) REFERENCES rooms(id) ON DELETE CASCADE,
    player_id INTEGER REFERENCES players(id),
    is_ready BOOLEAN DEFAULT FALSE,
    is_host BOOLEAN DEFAULT FALSE,
    score INTEGER DEFAULT 0,
    joined_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (room_id, player_id)
);

CREATE TABLE IF NOT EXISTS matchmaking_queue (
    player_id INTEGER PRIMARY KEY REFERENCES players(id),
    game_mode VARCHAR(30) NOT NULL,
    skill_rating INTEGER DEFAULT 1000,
    joined_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS game_history (
    id SERIAL PRIMARY KEY,
    room_id VARCHAR(50),
    player_id INTEGER REFERENCES players(id),
    game_mode VARCHAR(30),
    score INTEGER,
    won BOOLEAN,
    played_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_players_google_id ON players(google_id);
CREATE INDEX IF NOT EXISTS idx_players_guest_id ON players(guest_id);
CREATE INDEX IF NOT EXISTS idx_players_skill_rating ON players(skill_rating DESC);
CREATE INDEX IF NOT EXISTS idx_rooms_status ON rooms(status);
CREATE INDEX IF NOT EXISTS idx_matchmaking_game_mode ON matchmaking_queue(game_mode, skill_rating);
CREATE INDEX IF NOT EXISTS idx_game_history_player ON game_history(player_id);
CREATE INDEX IF NOT EXISTS idx_game_history_score ON game_history(score DESC);
