CREATE TABLE clipboard_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id > 0),
    content_type TEXT NOT NULL CHECK (content_type IN ('text', 'image')),
    text_content TEXT,
    file_path TEXT,
    content_hash TEXT NOT NULL CHECK (
        length(content_hash) = 64
        AND content_hash NOT GLOB '*[^0-9a-f]*'
    ),
    source_application TEXT CHECK (
        source_application IS NULL OR length(source_application) <= 256
    ),
    source_process TEXT CHECK (
        source_process IS NULL OR length(source_process) <= 512
    ),
    captured_at_ms INTEGER NOT NULL CHECK (
        captured_at_ms >= 0 AND captured_at_ms <= 9007199254740991
    ),
    byte_size INTEGER NOT NULL CHECK (
        byte_size >= 0 AND byte_size <= 9007199254740991
    ),
    is_favorite INTEGER NOT NULL DEFAULT 0 CHECK (is_favorite IN (0, 1)),
    CHECK (
        (
            content_type = 'text'
            AND text_content IS NOT NULL
            AND file_path IS NULL
            AND length(CAST(text_content AS BLOB)) <= 4194304
            AND byte_size = length(CAST(text_content AS BLOB))
        )
        OR
        (content_type = 'image' AND text_content IS NULL AND file_path IS NOT NULL)
    ),
    UNIQUE (content_type, content_hash)
);
CREATE INDEX clipboard_history_recency_idx
    ON clipboard_history (captured_at_ms DESC, id DESC);
CREATE INDEX clipboard_history_favorite_recency_idx
    ON clipboard_history (is_favorite, captured_at_ms DESC, id DESC);
