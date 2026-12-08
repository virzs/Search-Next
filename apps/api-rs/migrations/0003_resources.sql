CREATE TABLE resources (
    id UUID PRIMARY KEY,
    storage_service TEXT NOT NULL CHECK (storage_service IN ('local', 'r2')),
    name TEXT NOT NULL,
    object_key TEXT NOT NULL,
    dir TEXT NOT NULL DEFAULT '',
    mimetype TEXT NOT NULL,
    size_bytes BIGINT NOT NULL CHECK (size_bytes >= 0),
    url TEXT NOT NULL,
    width INTEGER,
    height INTEGER,
    exif JSONB,
    parent_resource_id UUID REFERENCES resources(id) ON DELETE SET NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER resources_updated_at BEFORE UPDATE ON resources
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE UNIQUE INDEX resources_active_key ON resources(storage_service, object_key) WHERE deleted_at IS NULL;
CREATE INDEX resources_active_service ON resources(storage_service, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX resources_recycle ON resources(deleted_at DESC) WHERE deleted_at IS NOT NULL;
CREATE INDEX resources_parent ON resources(parent_resource_id) WHERE parent_resource_id IS NOT NULL;

CREATE TABLE resource_associations (
    id UUID PRIMARY KEY,
    resource_id UUID NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
    target_type TEXT NOT NULL,
    target_id UUID NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE(resource_id, target_type, target_id)
);
CREATE INDEX resource_associations_target ON resource_associations(target_type, target_id);

ALTER TABLE users ADD CONSTRAINT users_avatar_resource_fk
    FOREIGN KEY (avatar_resource_id) REFERENCES resources(id) ON DELETE SET NULL NOT VALID;
-- Phase 1 允许保存尚未导入的资源 ID。保留旧值，新写入立即受外键保护。
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM users WHERE avatar_resource_id IS NOT NULL) THEN
        ALTER TABLE users VALIDATE CONSTRAINT users_avatar_resource_fk;
    END IF;
END;
$$;
