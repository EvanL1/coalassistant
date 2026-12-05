-- 同一分析编号代表一次送检；同名煤允许多批，缺测保留 NULL。
CREATE TABLE IF NOT EXISTS coal_assay_samples (
    analysis_id TEXT PRIMARY KEY NOT NULL,
    report_id TEXT NOT NULL,
    sample_date TEXT NOT NULL,
    sample_name TEXT NOT NULL,
    client_name TEXT,
    coal_use TEXT NOT NULL,
    classification_basis TEXT NOT NULL,
    petro_assessment TEXT,
    petro_sd DOUBLE PRECISION CHECK (petro_sd >= 0),
    rran DOUBLE PRECISION CHECK (rran BETWEEN 0 AND 100),
    rmax DOUBLE PRECISION CHECK (rmax BETWEEN 0 AND 100),
    mt DOUBLE PRECISION,
    ad DOUBLE PRECISION,
    vdaf DOUBLE PRECISION,
    crc INTEGER,
    sulfur_dry DOUBLE PRECISION,
    g_index INTEGER,
    x_mm DOUBLE PRECISION,
    y_mm DOUBLE PRECISION,
    curve_type TEXT
);

CREATE TABLE IF NOT EXISTS coal_assay_intervals (
    analysis_id TEXT NOT NULL REFERENCES coal_assay_samples(analysis_id),
    rran_interval TEXT NOT NULL,
    share_pct DOUBLE PRECISION NOT NULL CHECK (share_pct BETWEEN 0 AND 100),
    PRIMARY KEY (analysis_id, rran_interval)
);

CREATE TABLE IF NOT EXISTS coal_assay_sources (
    analysis_id TEXT NOT NULL REFERENCES coal_assay_samples(analysis_id),
    filename TEXT NOT NULL,
    location TEXT NOT NULL,
    content TEXT NOT NULL,
    PRIMARY KEY (analysis_id, filename, location, content)
);

-- PostgreSQL 专用：客户端通过已登录的应用服务读取。
ALTER TABLE coal_assay_samples ENABLE ROW LEVEL SECURITY;
ALTER TABLE coal_assay_intervals ENABLE ROW LEVEL SECURITY;
ALTER TABLE coal_assay_sources ENABLE ROW LEVEL SECURITY;
DO $$
DECLARE
    api_role TEXT;
BEGIN
    FOREACH api_role IN ARRAY ARRAY['anon', 'authenticated'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = api_role) THEN
            EXECUTE format('REVOKE ALL ON coal_assay_samples, coal_assay_intervals, coal_assay_sources FROM %I', api_role);
        END IF;
    END LOOP;
END $$;
