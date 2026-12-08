-- Bifrost 负责网关目录、密钥池与日志。用户余额及其历史流水独立保留。
DROP TABLE IF EXISTS ai_request_logs, ai_consumer_key_models, ai_consumer_keys,
    ai_provider_models, ai_models, ai_providers CASCADE;

CREATE TABLE ai_provider_policies (
    provider TEXT PRIMARY KEY CHECK (btrim(provider) <> ''),
    display_name TEXT,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    allow_byok BOOLEAN NOT NULL DEFAULT FALSE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    description TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE TABLE ai_model_policies (
    id UUID PRIMARY KEY,
    provider TEXT NOT NULL CHECK (btrim(provider) <> ''),
    model TEXT NOT NULL CHECK (btrim(model) <> ''),
    display_name TEXT,
    enabled BOOLEAN NOT NULL DEFAULT FALSE,
    allow_byok BOOLEAN NOT NULL DEFAULT TRUE,
    cost_multiplier NUMERIC(10,4) NOT NULL DEFAULT 1 CHECK (cost_multiplier >= 0),
    sort_order INTEGER NOT NULL DEFAULT 0,
    description TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (provider, model)
);
CREATE TABLE user_ai_keys (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK (btrim(provider) <> ''),
    label TEXT NOT NULL DEFAULT '',
    api_key_encrypted TEXT NOT NULL,
    api_key_preview TEXT NOT NULL,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    last_used_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (user_id, provider)
);
CREATE TRIGGER ai_provider_policies_updated BEFORE UPDATE ON ai_provider_policies
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER ai_model_policies_updated BEFORE UPDATE ON ai_model_policies
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER user_ai_keys_updated BEFORE UPDATE ON user_ai_keys
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- 对外分发 Key 的整个业务已退役。保留权限历史记录供审计。
WITH retired AS (
    UPDATE permissions SET deleted_at = now(), is_stale = false
    WHERE source = 'auto' AND deleted_at IS NULL
      AND (code = 'ai.consumer_keys' OR path = '/ai/consumer-keys' OR path LIKE '/ai/consumer-keys/%')
    RETURNING id
), removed AS (
    DELETE FROM role_permissions WHERE permission_id IN (SELECT id FROM retired) RETURNING role_id
)
UPDATE users SET rbac_version = rbac_version + 1
WHERE deleted_at IS NULL AND id IN (SELECT user_id FROM user_roles WHERE role_id IN (SELECT role_id FROM removed));
