-- Redis 暂不可用时仍能核验已登出的访问凭据。过期记录随下一次登出回收。
CREATE TABLE auth_revocations (
    jti UUID PRIMARY KEY,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX auth_revocations_expiry ON auth_revocations(expires_at);

-- 扩展在整个数据库安装一次；测试 schema 和多实例启动须共享安装锁。
DO $$
DECLARE
    ext_schema name;
BEGIN
    PERFORM pg_advisory_xact_lock(5152007);
    BEGIN
        CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;
    EXCEPTION WHEN insufficient_privilege OR feature_not_supported OR undefined_file THEN
        RAISE WARNING 'pg_trgm 未安装，关键词搜索将继续可用，请由数据库管理员启用扩展并补建索引';
        RETURN;
    END;
    SELECT n.nspname INTO STRICT ext_schema FROM pg_extension e
        JOIN pg_namespace n ON n.oid = e.extnamespace WHERE e.extname = 'pg_trgm';
    -- 表达式与查询保持一致，网站和用户支持跨字段的连续子串。
    EXECUTE format('CREATE INDEX websites_live_search_trgm ON websites USING gin ((name || '' '' || url) %I.gin_trgm_ops) WHERE deleted_at IS NULL', ext_schema);
    EXECUTE format('CREATE INDEX apps_live_search_trgm ON apps USING gin (name %I.gin_trgm_ops) WHERE deleted_at IS NULL', ext_schema);
    EXECUTE format('CREATE INDEX wallpapers_live_search_trgm ON wallpapers USING gin (name %I.gin_trgm_ops) WHERE deleted_at IS NULL', ext_schema);
    EXECUTE format('CREATE INDEX users_live_search_trgm ON users USING gin ((username || '' '' || email || coalesce('' '' || nickname, '''')) %I.gin_trgm_ops) WHERE deleted_at IS NULL', ext_schema);
END $$;
