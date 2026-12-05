-- 保留已经记录的数值。此后留空表示待询，显式 0 表示零运费。
ALTER TABLE coal_quotes
    ALTER COLUMN frt DROP DEFAULT,
    ALTER COLUMN frt DROP NOT NULL;
