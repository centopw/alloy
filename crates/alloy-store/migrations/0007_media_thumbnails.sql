-- Network-side thumbnail reference and its own cache entry. `thumbnail_ref` is the network's
-- opaque reference (never parsed by the host) and `thumbnail_mime` is the preview's own type, so
-- a Messenger jpeg preview on a `video/mp4` row is never cached as `.mp4`. `thumbnail_path` is
-- the cached thumbnail; it never shares the full file's `local_path`/`sha256`/`fetched_at`.
ALTER TABLE media ADD COLUMN thumbnail_ref TEXT;
ALTER TABLE media ADD COLUMN thumbnail_mime TEXT;
ALTER TABLE media ADD COLUMN thumbnail_path TEXT;
