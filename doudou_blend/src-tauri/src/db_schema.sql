-- 化验、价格缺失用 NULL 表示。表格与外部 SQLite 编辑器读写同一组列。
CREATE TABLE coals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE CHECK (length(trim(name)) > 0 AND name = trim(name)),
    coal_type TEXT, province TEXT, city TEXT, county TEXT, form TEXT,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    S REAL CHECK (S BETWEEN 0 AND 100),
    A REAL CHECK (A BETWEEN 0 AND 100),
    V REAL CHECK (V BETWEEN 0 AND 100),
    G REAL CHECK (G BETWEEN 0 AND 100),
    Y REAL CHECK (Y >= 0 AND Y < 1e999),
    petro REAL CHECK (petro >= 0 AND petro < 1e999),
    CSR REAL CHECK (CSR BETWEEN 0 AND 100),
    M REAL CHECK (M BETWEEN 0 AND 100),
    fob REAL CHECK (fob > 0 AND fob < 1e999),
    frt REAL CHECK (frt >= 0 AND frt < 1e999),
    master_name TEXT UNIQUE,
    CHECK (archived = 0 OR enabled = 0),
    CHECK (name <> '灵煤' OR archived = 1),
    CHECK (master_name IS NOT '灵煤' OR name = '灵煤')
) STRICT;

CREATE TRIGGER preserve_origin BEFORE UPDATE OF master_name ON coals
WHEN NEW.master_name IS NOT OLD.master_name
BEGIN SELECT RAISE(ABORT, '煤库来源不能更改'); END;

CREATE TRIGGER preserve_archived_mine BEFORE DELETE ON coals
WHEN OLD.master_name = '灵煤'
BEGIN SELECT RAISE(ABORT, '灵煤已永久停用，请保留化验记录'); END;

CREATE TABLE contract (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    tons REAL NOT NULL CHECK (tons > 0 AND tons < 1e999),
    shovel_tons REAL NOT NULL DEFAULT 3 CHECK (shovel_tons > 0 AND shovel_tons < 1e999),
    specs TEXT NOT NULL CHECK (json_valid(specs) AND json_type(specs) = 'array')
) STRICT;

CREATE TABLE history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    plan TEXT NOT NULL CHECK (json_valid(plan) AND json_type(plan) = 'object'),
    measured_csr REAL CHECK (measured_csr BETWEEN 0 AND 100)
) STRICT;

PRAGMA application_id = 1145324108;
PRAGMA user_version = 1;

CREATE TABLE pricing (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    price_factor TEXT NOT NULL CHECK (json_valid(price_factor) AND json_type(price_factor) = 'object')
) STRICT;
