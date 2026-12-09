CREATE TABLE IF NOT EXISTS meta(
  k TEXT PRIMARY KEY,
  v TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS document(
  id TEXT PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  sha256 TEXT NOT NULL,
  title TEXT,
  language TEXT,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS chunk(
  id TEXT PRIMARY KEY,
  document_id TEXT NOT NULL,
  ord INTEGER NOT NULL,
  content TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  page INTEGER,
  language TEXT,
  start_line INTEGER,
  end_line INTEGER,
  created_at TEXT NOT NULL,
  done INTEGER NOT NULL DEFAULT 0,
  UNIQUE(document_id, ord)
);
CREATE INDEX IF NOT EXISTS idx_chunk_document ON chunk(document_id, ord);

CREATE VIRTUAL TABLE IF NOT EXISTS chunk_fts USING fts5(
  content,
  tokenize='trigram'
);

CREATE TABLE IF NOT EXISTS claim(
  id INTEGER PRIMARY KEY,
  s TEXT NOT NULL,
  p TEXT NOT NULL,
  o TEXT NOT NULL,
  o_kind TEXT NOT NULL CHECK(o_kind IN ('iri', 'literal')),
  o_datatype TEXT NOT NULL DEFAULT '',
  o_lang TEXT NOT NULL DEFAULT '',
  document_id TEXT NOT NULL,
  chunk_id TEXT NOT NULL,
  batch_id TEXT NOT NULL DEFAULT '',
  extractor TEXT NOT NULL DEFAULT '',
  confidence REAL,
  observed_at TEXT NOT NULL,
  valid_from TEXT,
  valid_to TEXT,
  evidence TEXT,
  UNIQUE(s, p, o, o_kind, o_datatype, o_lang, chunk_id, document_id)
);
CREATE INDEX IF NOT EXISTS idx_claim_spo ON claim(s, p, o);
CREATE INDEX IF NOT EXISTS idx_claim_chunk ON claim(chunk_id);
CREATE INDEX IF NOT EXISTS idx_claim_s ON claim(s);
CREATE INDEX IF NOT EXISTS idx_claim_o ON claim(o);
CREATE INDEX IF NOT EXISTS idx_claim_document ON claim(document_id);

CREATE TABLE IF NOT EXISTS pending_claim(
  id INTEGER PRIMARY KEY,
  s TEXT NOT NULL,
  p TEXT NOT NULL,
  o TEXT NOT NULL,
  o_kind TEXT NOT NULL CHECK(o_kind IN ('iri', 'literal')),
  o_datatype TEXT NOT NULL DEFAULT '',
  o_lang TEXT NOT NULL DEFAULT '',
  document_id TEXT NOT NULL,
  chunk_id TEXT NOT NULL,
  batch_id TEXT NOT NULL DEFAULT '',
  extractor TEXT NOT NULL DEFAULT '',
  confidence REAL,
  observed_at TEXT NOT NULL,
  valid_from TEXT,
  valid_to TEXT,
  evidence TEXT,
  reason TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pending_chunk ON pending_claim(chunk_id);
CREATE INDEX IF NOT EXISTS idx_pending_document ON pending_claim(document_id);

CREATE TABLE IF NOT EXISTS proposal(
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL CHECK(kind IN ('class', 'object_property', 'data_property')),
  iri TEXT NOT NULL,
  label TEXT,
  parent TEXT,
  domain TEXT,
  range TEXT,
  definition TEXT,
  status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending', 'approved', 'rejected')),
  created_at TEXT NOT NULL,
  decided_at TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_proposal_pending
  ON proposal(iri) WHERE status = 'pending';

CREATE TABLE IF NOT EXISTS outbox(
  id INTEGER PRIMARY KEY,
  op TEXT NOT NULL CHECK(op IN ('ins', 'del')),
  s TEXT NOT NULL,
  p TEXT NOT NULL,
  o TEXT NOT NULL,
  o_kind TEXT NOT NULL CHECK(o_kind IN ('iri', 'literal')),
  o_datatype TEXT NOT NULL DEFAULT '',
  o_lang TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_outbox_id ON outbox(id);

CREATE TABLE IF NOT EXISTS batch(
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  status TEXT NOT NULL,
  created_at TEXT NOT NULL,
  finished_at TEXT,
  note TEXT
);

CREATE TABLE IF NOT EXISTS entity(
  iri TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  label TEXT,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_entity_label ON entity(label);

CREATE UNIQUE INDEX IF NOT EXISTS idx_outbox_triple
  ON outbox(op, s, p, o, o_kind, o_datatype, o_lang);
