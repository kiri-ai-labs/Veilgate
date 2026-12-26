CREATE TABLE cloud_charges (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL,
    api_key_id TEXT,
    user_id TEXT,
    created_at REAL NOT NULL,
    cost_usd REAL NOT NULL CHECK (cost_usd >= 0),
    estimated INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX cloud_charges_request ON cloud_charges (request_id);
CREATE INDEX cloud_charges_month ON cloud_charges (created_at);
CREATE INDEX cloud_charges_key_month ON cloud_charges (api_key_id, created_at);
CREATE INDEX cloud_charges_user_month ON cloud_charges (user_id, created_at);
