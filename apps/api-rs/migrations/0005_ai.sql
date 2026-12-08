CREATE TABLE ai_providers (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    display_name TEXT NOT NULL CHECK (btrim(display_name) <> ''),
    provider_type TEXT NOT NULL DEFAULT 'openai',
    base_url TEXT NOT NULL,
    api_key_encrypted TEXT NOT NULL DEFAULT '',
    api_key_preview TEXT NOT NULL DEFAULT '',
    test_model TEXT,
    priority INTEGER NOT NULL DEFAULT 0,
    timeout_ms INTEGER NOT NULL DEFAULT 60000 CHECK (timeout_ms BETWEEN 1 AND 600000),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    description TEXT NOT NULL DEFAULT '',
    last_tested_at TIMESTAMPTZ,
    last_test_status TEXT,
    last_test_message TEXT,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER ai_providers_updated_at BEFORE UPDATE ON ai_providers
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE ai_models (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    public_name TEXT NOT NULL CHECK (btrim(public_name) <> ''),
    display_name TEXT NOT NULL CHECK (btrim(display_name) <> ''),
    context_window INTEGER CHECK (context_window > 0),
    input_price_per_1k NUMERIC(12,6) NOT NULL DEFAULT 0 CHECK (input_price_per_1k >= 0),
    output_price_per_1k NUMERIC(12,6) NOT NULL DEFAULT 0 CHECK (output_price_per_1k >= 0),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    description TEXT,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER ai_models_updated_at BEFORE UPDATE ON ai_models
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE ai_provider_models (
    id UUID PRIMARY KEY,
    provider_id UUID NOT NULL REFERENCES ai_providers(id) ON DELETE CASCADE,
    ai_model_id UUID NOT NULL REFERENCES ai_models(id) ON DELETE CASCADE,
    upstream_model TEXT NOT NULL CHECK (btrim(upstream_model) <> ''),
    priority INTEGER NOT NULL DEFAULT 0,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    tag TEXT NOT NULL DEFAULT 'official' CHECK (tag IN ('official','proxy')),
    cost_input_price_per_1k NUMERIC(12,6) NOT NULL DEFAULT 0 CHECK (cost_input_price_per_1k >= 0),
    cost_output_price_per_1k NUMERIC(12,6) NOT NULL DEFAULT 0 CHECK (cost_output_price_per_1k >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER ai_provider_models_updated_at BEFORE UPDATE ON ai_provider_models
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE ai_consumer_keys (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    key_hash TEXT NOT NULL UNIQUE,
    key_preview TEXT NOT NULL,
    owner_user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    expires_at TIMESTAMPTZ,
    usage_count BIGINT NOT NULL DEFAULT 0,
    last_used_at TIMESTAMPTZ,
    description TEXT,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER ai_consumer_keys_updated_at BEFORE UPDATE ON ai_consumer_keys
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE ai_presets (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    system_prompt TEXT NOT NULL,
    user_prompt TEXT,
    temperature DOUBLE PRECISION NOT NULL DEFAULT 0.7 CHECK (temperature BETWEEN 0 AND 2),
    max_tokens INTEGER NOT NULL DEFAULT 2048 CHECK (max_tokens > 0),
    max_context INTEGER NOT NULL DEFAULT 10 CHECK (max_context > 0),
    stream BOOLEAN NOT NULL DEFAULT TRUE,
    config JSONB NOT NULL DEFAULT '{}'::jsonb,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    description TEXT NOT NULL DEFAULT '',
    tags TEXT[] NOT NULL DEFAULT '{}',
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER ai_presets_updated_at BEFORE UPDATE ON ai_presets
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE ai_comfy_jobs (
    id UUID PRIMARY KEY,
    user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    job_type TEXT NOT NULL CHECK (job_type IN ('text2image','image2image')),
    status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','running','completed','failed')),
    prompt_payload JSONB NOT NULL,
    result_payload JSONB,
    error_message TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER ai_comfy_jobs_updated_at BEFORE UPDATE ON ai_comfy_jobs
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE ai_search_records (
    id UUID PRIMARY KEY,
    user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    query TEXT NOT NULL,
    provider_name TEXT,
    model_name TEXT,
    sources JSONB NOT NULL DEFAULT '[]'::jsonb,
    answer TEXT,
    status TEXT NOT NULL DEFAULT 'completed' CHECK (status IN ('running','completed','failed')),
    latency_ms INTEGER DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE TRIGGER ai_search_records_updated_at BEFORE UPDATE ON ai_search_records
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE UNIQUE INDEX ai_providers_live_name ON ai_providers(lower(name)) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX ai_models_live_public_name ON ai_models(lower(public_name)) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX ai_provider_models_live_route ON ai_provider_models(provider_id,ai_model_id,upstream_model) WHERE deleted_at IS NULL;
CREATE INDEX ai_provider_models_routing ON ai_provider_models(ai_model_id,priority DESC) WHERE enabled AND deleted_at IS NULL;
CREATE INDEX ai_consumer_keys_live_owner ON ai_consumer_keys(owner_user_id) WHERE deleted_at IS NULL;
CREATE INDEX ai_presets_live ON ai_presets(created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX ai_comfy_jobs_queue ON ai_comfy_jobs(user_id,status,created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX ai_search_history ON ai_search_records(user_id,created_at DESC) WHERE deleted_at IS NULL;

CREATE TABLE ai_consumer_key_models (
    consumer_key_id UUID REFERENCES ai_consumer_keys(id) ON DELETE CASCADE,
    ai_model_id UUID REFERENCES ai_models(id) ON DELETE CASCADE,
    PRIMARY KEY(consumer_key_id,ai_model_id)
);

CREATE TABLE ai_request_logs (
    id UUID PRIMARY KEY,
    consumer_key_id UUID REFERENCES ai_consumer_keys(id) ON DELETE SET NULL,
    consumer_key_preview TEXT,
    owner_user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    ai_model_id UUID REFERENCES ai_models(id) ON DELETE SET NULL,
    model_name TEXT NOT NULL,
    provider_model_id UUID REFERENCES ai_provider_models(id) ON DELETE SET NULL,
    provider_id UUID REFERENCES ai_providers(id) ON DELETE SET NULL,
    upstream_model TEXT,
    status TEXT NOT NULL CHECK (status IN ('success','error')),
    stream BOOLEAN NOT NULL DEFAULT FALSE,
    prompt_tokens INTEGER DEFAULT 0,
    completion_tokens INTEGER DEFAULT 0,
    total_tokens INTEGER DEFAULT 0,
    estimated_cost NUMERIC(14,6) DEFAULT 0,
    charged_integral INTEGER DEFAULT 0,
    upstream_cost NUMERIC(14,6) DEFAULT 0,
    balance_before INTEGER,
    balance_after INTEGER,
    billing_status TEXT,
    is_fallback BOOLEAN NOT NULL DEFAULT FALSE,
    fallback_index INTEGER NOT NULL DEFAULT 0,
    latency_ms INTEGER NOT NULL DEFAULT 0,
    upstream_status INTEGER,
    error_message TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX ai_logs_time ON ai_request_logs(created_at DESC,id DESC);
CREATE INDEX ai_logs_user_time ON ai_request_logs(owner_user_id,created_at DESC);
CREATE INDEX ai_logs_route_time ON ai_request_logs(ai_model_id,provider_id,created_at DESC);
