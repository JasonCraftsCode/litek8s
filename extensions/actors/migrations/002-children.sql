-- Stored separately from the original inventory conformance fixture.
-- Never delete expired, retired or replaced allocations. They still count
-- against the root's cumulative descendant, compute and spending limits.
CREATE TABLE IF NOT EXISTS child_templates(
    tenant TEXT NOT NULL, root TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
    body TEXT NOT NULL, PRIMARY KEY(tenant,root,revision)
) STRICT;
CREATE TABLE IF NOT EXISTS child_instances(
    tenant TEXT NOT NULL, id TEXT NOT NULL, root TEXT NOT NULL, parent TEXT NOT NULL,
    revision INTEGER NOT NULL, expires INTEGER NOT NULL,
    retired INTEGER NOT NULL CHECK(retired IN(0,1)),
    compute_ms INTEGER NOT NULL CHECK(compute_ms>=0),
    micros INTEGER NOT NULL CHECK(micros>=0), body TEXT NOT NULL,
    PRIMARY KEY(tenant,id)
) STRICT;
CREATE INDEX IF NOT EXISTS child_capacity ON child_instances(tenant,root,retired,expires);
CREATE INDEX IF NOT EXISTS child_parent ON child_instances(tenant,parent,retired);
CREATE TABLE IF NOT EXISTS child_actions(
    tenant TEXT NOT NULL, caller TEXT NOT NULL, scope TEXT NOT NULL,
    request_key TEXT NOT NULL, digest TEXT NOT NULL, result TEXT NOT NULL,
    PRIMARY KEY(tenant,caller,scope,request_key)
) STRICT;
