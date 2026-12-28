PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
CREATE TABLE IF NOT EXISTS site(
  singleton INTEGER PRIMARY KEY CHECK(singleton=1), cluster_uid TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS grants(
  tenant TEXT NOT NULL, target TEXT NOT NULL, body TEXT NOT NULL,
  PRIMARY KEY(tenant,target)
) STRICT;
CREATE TABLE IF NOT EXISTS issues(
  tenant TEXT NOT NULL, operation TEXT NOT NULL, installation TEXT NOT NULL,
  digest TEXT NOT NULL, approval TEXT NOT NULL, outcome TEXT,
  uninstall INTEGER NOT NULL, revision INTEGER NOT NULL,
  PRIMARY KEY(tenant,operation), UNIQUE(tenant,approval)
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS outstanding_change ON issues(installation) WHERE outcome IS NULL;
CREATE TABLE IF NOT EXISTS audit(
  sequence INTEGER PRIMARY KEY, at INTEGER NOT NULL, event TEXT NOT NULL
) STRICT;
