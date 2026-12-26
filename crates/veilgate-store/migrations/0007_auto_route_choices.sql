CREATE TABLE auto_route_choices (
    fingerprint TEXT NOT NULL,
    request_id TEXT NOT NULL REFERENCES requests(id) ON DELETE CASCADE,
    expires_at REAL NOT NULL,
    PRIMARY KEY (fingerprint, request_id)
);
CREATE INDEX auto_route_choices_expires ON auto_route_choices (expires_at);
