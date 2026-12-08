-- 历史对象与备份可继续读取，无须扫描存储桶或在迁移时重算全部快照。
ALTER TABLE resources ADD COLUMN sha256 TEXT;
CREATE INDEX resources_live_sha256 ON resources (storage_service, sha256)
    WHERE deleted_at IS NULL AND sha256 IS NOT NULL;
ALTER TABLE user_data_syncs ADD COLUMN content_hash TEXT;

ALTER TABLE admin_desktop_configs ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE user_desktop_configs ADD COLUMN version INTEGER NOT NULL DEFAULT 1;

-- 切换默认项也会修改之前的布局，两张表的所有写入路径均由数据库推进版本。
CREATE FUNCTION bump_desktop_version() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.version := OLD.version + 1;
    RETURN NEW;
END $$;
CREATE TRIGGER admin_desktop_version BEFORE UPDATE ON admin_desktop_configs
    FOR EACH ROW EXECUTE FUNCTION bump_desktop_version();
CREATE TRIGGER user_desktop_version BEFORE UPDATE ON user_desktop_configs
    FOR EACH ROW EXECUTE FUNCTION bump_desktop_version();
