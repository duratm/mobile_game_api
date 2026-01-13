CREATE TABLE IF NOT EXISTS users (
    google_id VARCHAR PRIMARY KEY,
    coins INTEGER NOT NULL DEFAULT 0,
    multiplier INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS inventory (
    user_id VARCHAR NOT NULL REFERENCES users(google_id),
    item_id INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_id)
);

