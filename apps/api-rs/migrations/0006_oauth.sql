-- OAuth 账号可以只绑定外部身份，现有密码哈希保留原值。
ALTER TABLE users ALTER COLUMN password_hash DROP NOT NULL;

CREATE TABLE oauth_providers (
    id UUID PRIMARY KEY,
    code TEXT NOT NULL CHECK (btrim(code) <> ''),
    display_name TEXT NOT NULL CHECK (btrim(display_name) <> ''),
    protocol TEXT NOT NULL CHECK (protocol IN ('oauth2', 'oidc')),
    icon TEXT,
    client_id TEXT NOT NULL CHECK (btrim(client_id) <> ''),
    client_secret_encrypted TEXT NOT NULL DEFAULT '',
    client_secret_preview TEXT NOT NULL DEFAULT '',
    issuer_url TEXT,
    auth_url TEXT,
    token_url TEXT,
    userinfo_url TEXT,
    scopes TEXT[] NOT NULL DEFAULT '{}',
    pkce_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    auto_register BOOLEAN NOT NULL DEFAULT TRUE,
    enabled BOOLEAN NOT NULL DEFAULT FALSE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    extra_config JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE UNIQUE INDEX oauth_providers_active_code
    ON oauth_providers (lower(code)) WHERE deleted_at IS NULL;
CREATE TRIGGER oauth_providers_updated_at BEFORE UPDATE ON oauth_providers
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE user_oauth_identities (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider_id UUID REFERENCES oauth_providers(id) ON DELETE SET NULL,
    provider_code TEXT NOT NULL CHECK (btrim(provider_code) <> ''),
    provider_subject TEXT NOT NULL CHECK (btrim(provider_subject) <> ''),
    provider_email TEXT,
    provider_username TEXT,
    avatar_url TEXT,
    raw_profile JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_login_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

-- 服务商编码按大小写折叠，外部身份标识按提供方返回的原值匹配。
CREATE UNIQUE INDEX user_oauth_identities_active_subject
    ON user_oauth_identities (lower(provider_code), provider_subject) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX user_oauth_identities_active_provider
    ON user_oauth_identities (user_id, lower(provider_code)) WHERE deleted_at IS NULL;
CREATE INDEX user_oauth_identities_active_user
    ON user_oauth_identities (user_id) WHERE deleted_at IS NULL;

CREATE TRIGGER user_oauth_identities_updated_at BEFORE UPDATE ON user_oauth_identities
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
