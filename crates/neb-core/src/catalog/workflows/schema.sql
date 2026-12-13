-- Additive to catalog version 15. Jobs outlive the library and batch, so
-- removal detaches the source instead of cascading a delete or blocking it.
-- bound_source is a private [root_key, storage_id, source_prefix] tuple.
CREATE TABLE IF NOT EXISTS workflow_jobs(
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    library_id TEXT NOT NULL,
    library_name TEXT NOT NULL,
    bound_source TEXT,
    folder TEXT,
    import_batch_id TEXT,
    stages_json TEXT NOT NULL,
    completed INTEGER NOT NULL DEFAULT 0 CHECK(completed BETWEEN 0 AND json_array_length(stages_json)),
    archived INTEGER NOT NULL DEFAULT 0 CHECK(archived IN (0,1)),
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK(folder IS NULL OR import_batch_id IS NULL)
);
CREATE INDEX IF NOT EXISTS workflow_jobs_library ON workflow_jobs(library_id, import_batch_id);
CREATE INDEX IF NOT EXISTS workflow_jobs_recent ON workflow_jobs(updated_at DESC, id);

-- Keep these guards in SQLite so a previous app version editing this catalog
-- cannot reassign pending jobs to a new directory with the same library ID.
CREATE TRIGGER IF NOT EXISTS workflow_library_rebound
AFTER UPDATE OF root_key, storage_id, source_prefix ON libraries
WHEN OLD.root_key IS NOT NEW.root_key OR OLD.storage_id IS NOT NEW.storage_id
  OR OLD.source_prefix IS NOT NEW.source_prefix
BEGIN
    UPDATE workflow_jobs SET bound_source=NULL, library_name=OLD.name, revision=revision+1,
        updated_at=max(updated_at, strftime('%Y-%m-%dT%H:%M:%f000000Z','now'))
    WHERE library_id=OLD.id AND bound_source IS NOT NULL
      AND bound_source IS NOT json_array(NEW.root_key,NEW.storage_id,NEW.source_prefix);
END;
CREATE TRIGGER IF NOT EXISTS workflow_library_removed AFTER DELETE ON libraries
BEGIN
    UPDATE workflow_jobs SET bound_source=NULL, library_name=OLD.name, revision=revision+1,
        updated_at=max(updated_at, strftime('%Y-%m-%dT%H:%M:%f000000Z','now'))
    WHERE library_id=OLD.id AND bound_source IS NOT NULL;
END;
CREATE TRIGGER IF NOT EXISTS workflow_batch_removed AFTER DELETE ON import_batches
BEGIN
    UPDATE workflow_jobs SET bound_source=NULL,
        library_name=coalesce((SELECT name FROM libraries WHERE id=OLD.library_id),library_name),
        revision=revision+1,
        updated_at=max(updated_at, strftime('%Y-%m-%dT%H:%M:%f000000Z','now'))
    WHERE library_id=OLD.library_id AND import_batch_id=OLD.id AND bound_source IS NOT NULL;
END;
