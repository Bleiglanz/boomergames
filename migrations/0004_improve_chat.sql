-- Persistent feedback & ideas chat for `/improve` (users + Claude AI participation).

CREATE TABLE IF NOT EXISTS improve_messages (
    id             bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    author_user_id bigint      REFERENCES users ON DELETE SET NULL,
    author_name    text        NOT NULL,
    is_ai          boolean     NOT NULL DEFAULT false,
    message        text        NOT NULL,
    created_at     timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS improve_messages_created_at_idx
    ON improve_messages (created_at DESC);
