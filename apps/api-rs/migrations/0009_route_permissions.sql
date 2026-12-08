-- 手工节点保留原授权，内置节点由启动同步迁移到接口目录。
ALTER TABLE permissions
    ADD COLUMN source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('auto', 'system', 'manual')),
    ADD COLUMN is_stale BOOLEAN NOT NULL DEFAULT FALSE;
UPDATE permissions SET source = 'system' WHERE is_system;
