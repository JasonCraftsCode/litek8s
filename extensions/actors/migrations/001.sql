CREATE TABLE IF NOT EXISTS sites(
    tenant TEXT PRIMARY KEY, facts TEXT NOT NULL, generation INTEGER NOT NULL DEFAULT 1,
    locked INTEGER NOT NULL DEFAULT 0 CHECK(locked IN(0,1))
) STRICT;
CREATE TABLE IF NOT EXISTS operations(
    tenant TEXT REFERENCES sites(tenant), id TEXT, scope TEXT NOT NULL, request_key TEXT NOT NULL,
    subject TEXT NOT NULL, attempt TEXT NOT NULL, state TEXT NOT NULL, data TEXT NOT NULL,
    PRIMARY KEY(tenant,id), UNIQUE(tenant,scope,request_key)
) STRICT;
CREATE INDEX IF NOT EXISTS inbox ON operations(tenant,state,subject);
CREATE TABLE IF NOT EXISTS balances(
    tenant TEXT, op TEXT, payer TEXT NOT NULL, order_id TEXT NOT NULL, sku TEXT NOT NULL,
    held INTEGER NOT NULL CHECK(held>=0), spent INTEGER NOT NULL CHECK(spent>=0),
    units INTEGER NOT NULL CHECK(units>=0), settled INTEGER NOT NULL CHECK(settled>=0),
    issued INTEGER NOT NULL CHECK(issued IN(0,1)), PRIMARY KEY(tenant,op)
) STRICT;
CREATE INDEX IF NOT EXISTS payer_limits ON balances(tenant,payer);
CREATE INDEX IF NOT EXISTS item_limits ON balances(tenant,order_id,sku);
CREATE TABLE IF NOT EXISTS receipts(
    tenant TEXT, account TEXT, id TEXT, op TEXT NOT NULL, evidence TEXT NOT NULL,
    PRIMARY KEY(tenant,account,id), FOREIGN KEY(tenant,op) REFERENCES operations(tenant,id)
) STRICT;
CREATE TABLE IF NOT EXISTS sources(
    tenant TEXT, attempt TEXT, source TEXT, PRIMARY KEY(tenant,attempt,source)
) STRICT;
CREATE TABLE IF NOT EXISTS children(
    tenant TEXT, root TEXT, request_key TEXT, owner TEXT NOT NULL,
    reserved INTEGER NOT NULL CHECK(reserved IN(0,1)), retired INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(tenant,root,request_key)
) STRICT;
CREATE TABLE IF NOT EXISTS audit(
    tenant TEXT, position INTEGER, previous TEXT NOT NULL, digest TEXT NOT NULL, payload TEXT NOT NULL,
    PRIMARY KEY(tenant,position)
) STRICT;
CREATE TRIGGER IF NOT EXISTS immutable_event BEFORE UPDATE ON audit
BEGIN SELECT RAISE(ABORT,'event is immutable'); END;
CREATE TRIGGER IF NOT EXISTS retain_event BEFORE DELETE ON audit
BEGIN SELECT RAISE(ABORT,'event is immutable'); END;
CREATE TABLE IF NOT EXISTS changes(
    tenant TEXT, id TEXT, actor TEXT NOT NULL, candidate TEXT NOT NULL, revision INTEGER NOT NULL,
    accepted INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(tenant,id)
) STRICT;
PRAGMA user_version=1;
