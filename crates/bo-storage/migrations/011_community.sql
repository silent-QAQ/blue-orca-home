CREATE TABLE community_drafts(
 id TEXT PRIMARY KEY, sid TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
 persona TEXT NOT NULL, persona_revision INTEGER NOT NULL,
 content TEXT NOT NULL, version INTEGER NOT NULL DEFAULT 1,
 state TEXT NOT NULL DEFAULT 'draft' CHECK(state IN ('draft','unknown','reported')),
 UNIQUE(sid,persona,persona_revision,content)
);
