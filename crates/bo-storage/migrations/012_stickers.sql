CREATE TABLE qq_stickers(id TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(8)))), media TEXT NOT NULL UNIQUE, label TEXT NOT NULL UNIQUE, digest BLOB NOT NULL);
