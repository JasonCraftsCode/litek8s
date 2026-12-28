CREATE TABLE IF NOT EXISTS profile(
    id INTEGER PRIMARY KEY CHECK(id=1), digest TEXT NOT NULL, clock INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS bindings(
    component TEXT NOT NULL, revision INTEGER NOT NULL, definition TEXT NOT NULL,
    PRIMARY KEY(component, revision)
) STRICT;
CREATE TABLE IF NOT EXISTS episodes(
    ref TEXT PRIMARY KEY, component TEXT NOT NULL, series TEXT NOT NULL,
    started TEXT NOT NULL, revision INTEGER NOT NULL, state TEXT NOT NULL,
    severity TEXT NOT NULL, opened INTEGER NOT NULL, rule INTEGER NOT NULL, binding INTEGER NOT NULL,
    synthetic INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX IF NOT EXISTS source ON episodes(component,series,started,revision);
CREATE TABLE IF NOT EXISTS sends(
    id TEXT PRIMARY KEY, episode TEXT NOT NULL REFERENCES episodes(ref),
    stage INTEGER NOT NULL, channel TEXT NOT NULL, target TEXT NOT NULL,
    binding INTEGER NOT NULL, due INTEGER NOT NULL, state TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0, provider TEXT,
    UNIQUE(episode,stage,channel)
) STRICT;
CREATE INDEX IF NOT EXISTS ready ON sends(state,due);
CREATE UNIQUE INDEX IF NOT EXISTS provider_delivery ON sends(provider) WHERE provider IS NOT NULL;
CREATE TABLE IF NOT EXISTS callbacks(
    component TEXT NOT NULL, event TEXT NOT NULL,
    PRIMARY KEY(component,event)
) STRICT;
CREATE TABLE IF NOT EXISTS spend(
    publisher TEXT NOT NULL, day INTEGER NOT NULL, category TEXT NOT NULL, units INTEGER NOT NULL,
    PRIMARY KEY(publisher,day,category)
) STRICT;
CREATE TABLE IF NOT EXISTS audit(
    id INTEGER PRIMARY KEY, component TEXT NOT NULL, at INTEGER NOT NULL,
    outcome TEXT NOT NULL, entry TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS component_history ON audit(component,id);
