CREATE TABLE users (
    id UUID PRIMARY KEY,
    username TEXT NOT NULL CHECK (btrim(username) <> ''),
    email TEXT NOT NULL CHECK (email = lower(email)),
    nickname TEXT,
    password_hash TEXT NOT NULL,
    avatar_url TEXT,
    avatar_resource_id UUID,
    status SMALLINT NOT NULL DEFAULT 1 CHECK (status BETWEEN 0 AND 2),
    user_type SMALLINT NOT NULL DEFAULT 1 CHECK (user_type IN (0,1)),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    session_version INTEGER NOT NULL DEFAULT 0,
    rbac_version BIGINT NOT NULL DEFAULT 0,
    integral INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id),
    updated_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE roles (
    id UUID PRIMARY KEY,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    is_system BOOLEAN NOT NULL DEFAULT FALSE,
    is_super_admin BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE permissions (
    id UUID PRIMARY KEY,
    code TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT,
    node_type SMALLINT NOT NULL DEFAULT 1 CHECK (node_type IN (0,1)),
    parent_id UUID REFERENCES permissions(id) ON DELETE SET NULL,
    method TEXT,
    path TEXT,
    is_system BOOLEAN NOT NULL DEFAULT TRUE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE invitation_codes (
    id UUID PRIMARY KEY,
    code TEXT NOT NULL UNIQUE,
    creator_id UUID NOT NULL REFERENCES users(id),
    role_id UUID NOT NULL REFERENCES roles(id),
    max_uses INTEGER NOT NULL DEFAULT 1 CHECK (max_uses > 0),
    use_count INTEGER NOT NULL DEFAULT 0 CHECK (use_count BETWEEN 0 AND max_uses),
    status SMALLINT NOT NULL DEFAULT 1 CHECK (status IN (0,1)),
    expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE projects (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL DEFAULT 'Search Next',
    description TEXT,
    login_config JSONB NOT NULL DEFAULT '{"title":"Search Next"}',
    register_config JSONB NOT NULL DEFAULT '{"allowRegister":true,"forceEmailCaptcha":false,"forceInvitationCode":false}',
    turnstile_config JSONB NOT NULL DEFAULT '{"enabled":false}',
    admin_access JSONB NOT NULL DEFAULT '{"loginRoleIds":[]}',
    release_config JSONB NOT NULL DEFAULT '{}',
    site_config JSONB NOT NULL DEFAULT '{"themeColor":"#1677ff"}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE legal_documents (
    id UUID PRIMARY KEY,
    doc_type TEXT NOT NULL CHECK (doc_type IN ('terms','privacy')),
    status TEXT NOT NULL CHECK (status IN ('draft','published')),
    title JSONB NOT NULL,
    content JSONB NOT NULL,
    change_summary TEXT,
    consent_version INTEGER NOT NULL DEFAULT 0,
    requires_reconfirmation BOOLEAN NOT NULL DEFAULT FALSE,
    published_at TIMESTAMPTZ,
    published_by UUID REFERENCES users(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE system_notices (
    id UUID PRIMARY KEY,
    notice_key TEXT NOT NULL,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    cover JSONB,
    effective_start TIMESTAMPTZ,
    effective_end TIMESTAMPTZ,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    source_key TEXT,
    source_url TEXT,
    created_by UUID NOT NULL REFERENCES users(id),
    CHECK (effective_end IS NULL OR effective_start IS NULL OR effective_end > effective_start),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE messages (
    id UUID PRIMARY KEY,
    user_id UUID REFERENCES users(id),
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    msg_type TEXT NOT NULL DEFAULT 'system',
    payload JSONB NOT NULL DEFAULT '{}',
    is_read BOOLEAN NOT NULL DEFAULT FALSE,
    read_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE versions (
    id UUID PRIMARY KEY,
    version TEXT NOT NULL,
    platform TEXT NOT NULL,
    title TEXT NOT NULL,
    description TEXT,
    download_url TEXT,
    force_update BOOLEAN NOT NULL DEFAULT FALSE,
    metadata JSONB NOT NULL DEFAULT '{}',
    published_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);

CREATE TABLE release_publications (
    id UUID PRIMARY KEY,
    component TEXT NOT NULL CHECK (component IN ('web','admin')),
    github_release_id BIGINT NOT NULL,
    tag_name TEXT NOT NULL,
    version TEXT NOT NULL,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    release_url TEXT NOT NULL,
    release_published_at TIMESTAMPTZ,
    published_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_by UUID REFERENCES users(id),
    UNIQUE (component, github_release_id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE UNIQUE INDEX users_active_email ON users(email) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX users_active_username ON users(lower(username)) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX roles_active_code ON roles(code) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX permissions_active_code ON permissions(code) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX projects_single_active ON projects((true)) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX legal_active_draft ON legal_documents(doc_type) WHERE status='draft' AND deleted_at IS NULL;
CREATE UNIQUE INDEX legal_published_version ON legal_documents(doc_type,consent_version) WHERE status='published' AND deleted_at IS NULL;
CREATE INDEX active_invitations ON invitation_codes(creator_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX active_notices ON system_notices(effective_start, effective_end) WHERE deleted_at IS NULL AND enabled;
CREATE INDEX active_messages ON messages(user_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX active_versions ON versions(platform, published_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX active_publications ON release_publications(component, published_at DESC) WHERE deleted_at IS NULL;

CREATE TABLE user_roles (
    user_id UUID REFERENCES users(id) ON DELETE CASCADE,
    role_id UUID REFERENCES roles(id) ON DELETE CASCADE,
    PRIMARY KEY(user_id,role_id)
);
CREATE INDEX user_roles_by_role ON user_roles(role_id);
CREATE TABLE role_permissions (
    role_id UUID REFERENCES roles(id) ON DELETE CASCADE,
    permission_id UUID REFERENCES permissions(id) ON DELETE CASCADE,
    PRIMARY KEY(role_id,permission_id)
);
CREATE TABLE invitation_redemptions (
    id UUID PRIMARY KEY,
    invitation_code_id UUID NOT NULL REFERENCES invitation_codes(id),
    user_id UUID NOT NULL REFERENCES users(id),
    redeemed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ,
    UNIQUE(invitation_code_id,user_id)
);
CREATE TABLE integral_logs (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id),
    delta INTEGER NOT NULL,
    balance_after INTEGER NOT NULL,
    reason TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX integral_logs_by_user ON integral_logs(user_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX active_redemptions ON invitation_redemptions(invitation_code_id, redeemed_at DESC) WHERE deleted_at IS NULL;
CREATE TABLE user_legal_confirmations (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id),
    doc_type TEXT NOT NULL CHECK(doc_type IN ('terms','privacy')),
    revision_id UUID NOT NULL REFERENCES legal_documents(id),
    consent_version INTEGER NOT NULL,
    first_confirmed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_confirmed_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    confirmation_count INTEGER NOT NULL DEFAULT 1,
    first_source TEXT NOT NULL,
    last_source TEXT NOT NULL,
    locale TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ,
    UNIQUE(user_id,doc_type)
);
CREATE INDEX active_confirmations ON user_legal_confirmations(user_id) WHERE deleted_at IS NULL;

-- 广播消息的已读状态按收件人保存。
CREATE TABLE message_reads (
    message_id UUID REFERENCES messages(id) ON DELETE CASCADE,
    user_id UUID REFERENCES users(id) ON DELETE CASCADE,
    read_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY(message_id,user_id)
);

CREATE TRIGGER users_updated_at BEFORE UPDATE ON users
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER roles_updated_at BEFORE UPDATE ON roles
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER permissions_updated_at BEFORE UPDATE ON permissions
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER invitation_codes_updated_at BEFORE UPDATE ON invitation_codes
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER projects_updated_at BEFORE UPDATE ON projects
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER legal_documents_updated_at BEFORE UPDATE ON legal_documents
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER system_notices_updated_at BEFORE UPDATE ON system_notices
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER messages_updated_at BEFORE UPDATE ON messages
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER versions_updated_at BEFORE UPDATE ON versions
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER release_publications_updated_at BEFORE UPDATE ON release_publications
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER invitation_redemptions_updated_at BEFORE UPDATE ON invitation_redemptions
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER integral_logs_updated_at BEFORE UPDATE ON integral_logs
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER user_legal_confirmations_updated_at BEFORE UPDATE ON user_legal_confirmations
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
