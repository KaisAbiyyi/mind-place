-- MP-R1-WP05A Part D: Agent-proposed draft packages (Amendment A decision T)
-- and per-generation owner attribution (staged_by_client_id).

-- 1. Record which client staged a generation (NULL for pre-v11 or owner-made).
ALTER TABLE curation_generations
  ADD COLUMN staged_by_client_id TEXT REFERENCES clients(id) ON DELETE RESTRICT;

CREATE INDEX idx_curation_generations_staged_by
  ON curation_generations(staged_by_client_id, status)
  WHERE staged_by_client_id IS NOT NULL;

DROP TRIGGER curation_generations_immutable_update;
CREATE TRIGGER curation_generations_immutable_update BEFORE UPDATE ON curation_generations
BEGIN
  SELECT RAISE(ABORT, 'invalid curation generation transition')
  WHERE NEW.id != OLD.id
    OR NEW.topic_id != OLD.topic_id
    OR NEW.run_id != OLD.run_id
    OR NEW.profile != OLD.profile
    OR NEW.asserted_by != OLD.asserted_by
    OR NEW.model_id IS NOT OLD.model_id
    OR NEW.base_generation_id IS NOT OLD.base_generation_id
    OR NEW.created_at_ms != OLD.created_at_ms
    OR NEW.staged_by_client_id IS NOT OLD.staged_by_client_id
    OR OLD.status != 'staged'
    OR NEW.status NOT IN ('published','rejected');
END;

-- 2. Extend topics with lifecycle, proposing generation, and provenance.
ALTER TABLE topics
  ADD COLUMN lifecycle TEXT NOT NULL DEFAULT 'active'
  CHECK(lifecycle IN ('staged','active','discarded'));

ALTER TABLE topics
  ADD COLUMN proposed_by_generation_id TEXT
  REFERENCES curation_generations(id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED;

ALTER TABLE topics
  ADD COLUMN asserted_by TEXT NOT NULL DEFAULT 'user'
  CHECK(asserted_by IN ('user','model','import','deterministic'));

DROP INDEX idx_topics_slug;
CREATE UNIQUE INDEX idx_topics_slug
  ON topics(slug)
  WHERE slug IS NOT NULL AND lifecycle = 'active';
CREATE INDEX idx_topics_lifecycle ON topics(lifecycle, slug, id);
CREATE INDEX idx_topics_proposed_by
  ON topics(proposed_by_generation_id)
  WHERE proposed_by_generation_id IS NOT NULL;

DROP TRIGGER topics_validate_insert;
CREATE TRIGGER topics_validate_insert BEFORE INSERT ON topics
BEGIN
  SELECT RAISE(ABORT, 'invalid topic')
  WHERE length(trim(NEW.name)) = 0
    OR NEW.parent_topic_id = NEW.id
    OR (NEW.slug IS NOT NULL AND (length(NEW.slug) NOT BETWEEN 1 AND 64 OR NEW.slug GLOB '*[^a-z0-9-]*'))
    OR (NEW.is_project = 0 AND NEW.work_status IS NOT NULL)
    OR (NEW.is_project = 1 AND NEW.work_status IS NULL)
    OR NEW.lifecycle = 'discarded'
    OR (NEW.lifecycle = 'staged' AND (NEW.proposed_by_generation_id IS NULL OR NEW.asserted_by = 'user' OR NEW.is_project != 0))
    OR (NEW.lifecycle = 'active' AND NEW.proposed_by_generation_id IS NOT NULL);
END;

DROP TRIGGER topics_validate_update;
CREATE TRIGGER topics_validate_update BEFORE UPDATE ON topics
BEGIN
  SELECT RAISE(ABORT, 'invalid topic')
  WHERE (NEW.name != OLD.name AND length(trim(NEW.name)) = 0)
    OR NEW.parent_topic_id = NEW.id
    OR (NEW.slug IS NOT NULL AND (length(NEW.slug) NOT BETWEEN 1 AND 64 OR NEW.slug GLOB '*[^a-z0-9-]*'))
    OR (NEW.is_project = 0 AND NEW.work_status IS NOT NULL)
    OR (NEW.is_project = 1 AND NEW.work_status IS NULL)
    OR NEW.asserted_by != OLD.asserted_by
    OR NEW.proposed_by_generation_id IS NOT OLD.proposed_by_generation_id
    OR NEW.created_at != OLD.created_at
    OR OLD.lifecycle = 'discarded'
    OR (OLD.lifecycle = 'active' AND NEW.lifecycle != 'active')
    OR (OLD.lifecycle = 'staged' AND (
         NEW.lifecycle NOT IN ('active','discarded')
         OR NEW.id != OLD.id
         OR NEW.slug IS NOT OLD.slug
         OR NEW.name != OLD.name
         OR NEW.parent_topic_id IS NOT OLD.parent_topic_id
         OR NEW.is_project != OLD.is_project
         OR NEW.work_status IS NOT OLD.work_status
         OR NEW.description IS NOT OLD.description
       ));
END;

CREATE TRIGGER topics_no_delete_staged_or_discarded BEFORE DELETE ON topics
WHEN OLD.lifecycle IN ('staged','discarded')
BEGIN
  SELECT RAISE(ABORT, 'immutable staged or discarded topic');
END;

-- 3. Rebuild topic_memberships to widen status with staged/discarded and bind
--    staged memberships to their staging generation.
CREATE TABLE topic_memberships_v11 (
  id TEXT PRIMARY KEY,
  topic_id TEXT NOT NULL REFERENCES topics(id) ON DELETE RESTRICT,
  member_kind TEXT NOT NULL CHECK(member_kind IN ('source','curated_node','memory_claim','document')),
  member_id TEXT NOT NULL CHECK(length(trim(member_id)) BETWEEN 1 AND 512),
  source_ref TEXT REFERENCES source_identities(id) ON DELETE RESTRICT,
  document_uri TEXT REFERENCES documents(uri) ON DELETE RESTRICT,
  curated_node_id TEXT REFERENCES curated_nodes(id) ON DELETE RESTRICT,
  memory_claim_id TEXT REFERENCES memory_claims(id) ON DELETE RESTRICT,
  role TEXT NOT NULL DEFAULT 'member' CHECK(role IN ('primary','member','related')),
  asserted_by TEXT NOT NULL CHECK(asserted_by IN ('user','model','import','deterministic')),
  epistemic_origin TEXT NOT NULL DEFAULT 'explicit' CHECK(epistemic_origin IN ('explicit','observed','inferred','summarized')),
  evidence_source_ref TEXT REFERENCES source_identities(id) ON DELETE RESTRICT,
  evidence_locator TEXT CHECK(evidence_locator IS NULL OR (length(trim(evidence_locator)) BETWEEN 1 AND 1024)),
  confidence REAL CHECK(confidence IS NULL OR (confidence BETWEEN 0.0 AND 1.0)),
  status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('staged','active','superseded','retracted','discarded')),
  superseded_by TEXT REFERENCES topic_memberships_v11(id) ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED,
  valid_from_ms INTEGER NOT NULL CHECK(valid_from_ms > 0),
  valid_until_ms INTEGER CHECK(valid_until_ms IS NULL OR valid_until_ms >= valid_from_ms),
  recorded_at_ms INTEGER NOT NULL CHECK(recorded_at_ms > 0),
  staged_generation_id TEXT REFERENCES curation_generations(id) ON DELETE RESTRICT,
  CHECK(
    (member_kind='source' AND source_ref=member_id AND document_uri IS NULL AND curated_node_id IS NULL AND memory_claim_id IS NULL) OR
    (member_kind='document' AND document_uri=member_id AND source_ref IS NULL AND curated_node_id IS NULL AND memory_claim_id IS NULL) OR
    (member_kind='curated_node' AND curated_node_id=member_id AND source_ref IS NULL AND document_uri IS NULL AND memory_claim_id IS NULL) OR
    (member_kind='memory_claim' AND memory_claim_id=member_id AND source_ref IS NULL AND document_uri IS NULL AND curated_node_id IS NULL)
  ),
  CHECK(asserted_by='user' OR evidence_source_ref IS NOT NULL),
  CHECK(superseded_by IS NULL OR status='superseded'),
  CHECK(superseded_by IS NULL OR superseded_by <> id),
  CHECK(status != 'staged' OR (staged_generation_id IS NOT NULL AND asserted_by != 'user')),
  CHECK(status != 'discarded' OR staged_generation_id IS NOT NULL)
) STRICT;

INSERT INTO topic_memberships_v11 (
  id, topic_id, member_kind, member_id,
  source_ref, document_uri, curated_node_id, memory_claim_id,
  role, asserted_by, epistemic_origin,
  evidence_source_ref, evidence_locator, confidence,
  status, superseded_by, valid_from_ms, valid_until_ms, recorded_at_ms,
  staged_generation_id
)
SELECT
  id, topic_id, member_kind, member_id,
  source_ref, document_uri, curated_node_id, memory_claim_id,
  role, asserted_by, epistemic_origin,
  evidence_source_ref, evidence_locator, confidence,
  status, superseded_by, valid_from_ms, valid_until_ms, recorded_at_ms,
  NULL
FROM topic_memberships;

DROP TABLE topic_memberships;
ALTER TABLE topic_memberships_v11 RENAME TO topic_memberships;

CREATE UNIQUE INDEX idx_topic_memberships_active
  ON topic_memberships(topic_id, member_kind, member_id)
  WHERE status='active';
CREATE UNIQUE INDEX idx_topic_memberships_staged_pkg
  ON topic_memberships(staged_generation_id, member_kind, member_id)
  WHERE staged_generation_id IS NOT NULL;
CREATE INDEX idx_topic_memberships_staged_gen
  ON topic_memberships(staged_generation_id, status)
  WHERE staged_generation_id IS NOT NULL;
CREATE INDEX idx_topic_memberships_member
  ON topic_memberships(member_kind, member_id, status);
CREATE INDEX idx_topic_memberships_evidence
  ON topic_memberships(evidence_source_ref);

CREATE TRIGGER topic_memberships_no_delete BEFORE DELETE ON topic_memberships
BEGIN SELECT RAISE(ABORT, 'immutable topic membership'); END;

CREATE TRIGGER topic_memberships_immutable_update BEFORE UPDATE ON topic_memberships
BEGIN
  SELECT RAISE(ABORT, 'immutable topic membership provenance')
  WHERE NEW.id != OLD.id
    OR NEW.topic_id != OLD.topic_id
    OR NEW.member_kind != OLD.member_kind
    OR NEW.member_id != OLD.member_id
    OR NEW.source_ref IS NOT OLD.source_ref
    OR NEW.document_uri IS NOT OLD.document_uri
    OR NEW.curated_node_id IS NOT OLD.curated_node_id
    OR NEW.memory_claim_id IS NOT OLD.memory_claim_id
    OR NEW.role != OLD.role
    OR NEW.asserted_by != OLD.asserted_by
    OR NEW.epistemic_origin != OLD.epistemic_origin
    OR NEW.evidence_source_ref IS NOT OLD.evidence_source_ref
    OR NEW.evidence_locator IS NOT OLD.evidence_locator
    OR NEW.confidence IS NOT OLD.confidence
    OR NEW.valid_from_ms != OLD.valid_from_ms
    OR NEW.recorded_at_ms != OLD.recorded_at_ms
    OR NEW.staged_generation_id IS NOT OLD.staged_generation_id
    OR (OLD.status = 'staged' AND NEW.status = 'active' AND NEW.valid_until_ms IS NOT NULL)
    OR NOT (
      (OLD.status = 'staged' AND NEW.status IN ('active','discarded')) OR
      (OLD.status = 'active' AND NEW.status IN ('superseded','retracted'))
    );
END;

-- 4. Record ops withheld at publish time (due to removed package members or
--    forgotten chats) so rebuild_curated_store reproduces projection_sha256.
CREATE TABLE curated_published_withheld_ops (
  generation_id TEXT NOT NULL,
  shard_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  reason TEXT NOT NULL CHECK(reason IN ('member_removed','source_redacted')),
  PRIMARY KEY(generation_id, shard_id, seq),
  FOREIGN KEY(generation_id, shard_id, seq)
    REFERENCES curated_op_log(generation_id, shard_id, seq) ON DELETE RESTRICT
) STRICT;

CREATE TRIGGER curated_published_withheld_ops_immutable_update
BEFORE UPDATE ON curated_published_withheld_ops
BEGIN SELECT RAISE(ABORT, 'immutable withheld op record'); END;

CREATE TRIGGER curated_published_withheld_ops_immutable_delete
BEFORE DELETE ON curated_published_withheld_ops
BEGIN SELECT RAISE(ABORT, 'immutable withheld op record'); END;
