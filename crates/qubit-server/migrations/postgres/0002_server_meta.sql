-- Server-wide key/value settings (e.g. the sealed QUBIT_SECRET_KEY check value).
CREATE TABLE server_meta (
    name  TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
