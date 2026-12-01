ALTER TABLE clipboard_history
    ADD COLUMN content_revision INTEGER NOT NULL DEFAULT 1
    CHECK (content_revision > 0 AND content_revision <= 9007199254740991);
ALTER TABLE clipboard_history ADD COLUMN source_icon_path TEXT;
