-- Run once as the separate schema owner in a dedicated, empty database.
-- The provisioner and runtime roles must already exist. Neither role owns
-- the database or inherits the schema owner's privileges.
BEGIN;
CREATE SCHEMA actors;
REVOKE ALL ON SCHEMA actors FROM PUBLIC;
CREATE TABLE actors.journals (
    tenant text PRIMARY KEY CHECK (length(tenant) BETWEEN 1 AND 128),
    format_version integer NOT NULL CHECK (format_version > 0),
    writer_epoch bigint NOT NULL CHECK (writer_epoch > 0),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    payload bytea NOT NULL CHECK (octet_length(payload) BETWEEN 512 AND 33554432)
);
GRANT USAGE ON SCHEMA actors TO actors_provision, actors_runtime;
GRANT INSERT (tenant,format_version,writer_epoch,digest,payload) ON actors.journals TO actors_provision;
GRANT SELECT, UPDATE (revision,digest,payload) ON actors.journals TO actors_runtime;
COMMIT;
