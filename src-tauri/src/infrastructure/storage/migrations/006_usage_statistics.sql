CREATE TABLE usage_statistics_daily (
    day TEXT PRIMARY KEY NOT NULL CHECK (
        length(day) = 10
        AND substr(day, 5, 1) = '-'
        AND substr(day, 8, 1) = '-'
    ),
    trigger_count INTEGER NOT NULL DEFAULT 0 CHECK (
        trigger_count >= 0 AND trigger_count <= 9007199254740991
    ),
    saved_seconds INTEGER NOT NULL DEFAULT 0 CHECK (
        saved_seconds >= 0 AND saved_seconds <= 9007199254740991
    )
);
