CREATE TABLE website_classifies (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    icon TEXT,
    parent_id UUID REFERENCES website_classifies(id) ON DELETE SET NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    enabled BOOLEAN NOT NULL DEFAULT true,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX website_classifies_live ON website_classifies (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER website_classifies_updated_at BEFORE UPDATE ON website_classifies
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE website_tags (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    color TEXT,
    description TEXT,
    enabled BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX website_tags_live ON website_tags (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER website_tags_updated_at BEFORE UPDATE ON website_tags
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE websites (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    url TEXT NOT NULL,
    description TEXT,
    icon TEXT,
    theme_color TEXT,
    classify_id UUID REFERENCES website_classifies(id) ON DELETE SET NULL,
    enabled BOOLEAN NOT NULL DEFAULT true,
    is_public BOOLEAN NOT NULL DEFAULT true,
    click_count BIGINT NOT NULL DEFAULT 0,
    sort_order INTEGER NOT NULL DEFAULT 0,
    owner_user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX websites_live ON websites (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER websites_updated_at BEFORE UPDATE ON websites
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE app_classifies (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    icon_resource_id UUID REFERENCES resources(id) ON DELETE SET NULL,
    parent_id UUID REFERENCES app_classifies(id) ON DELETE SET NULL,
    enabled BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX app_classifies_live ON app_classifies (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER app_classifies_updated_at BEFORE UPDATE ON app_classifies
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE apps (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    entry_file_name TEXT NOT NULL DEFAULT '',
    dir TEXT,
    icon_resource_id UUID REFERENCES resources(id) ON DELETE SET NULL,
    classify_id UUID REFERENCES app_classifies(id) ON DELETE SET NULL,
    enabled BOOLEAN NOT NULL DEFAULT true,
    version TEXT,
    source_type TEXT NOT NULL DEFAULT 'legacy' CHECK (source_type IN ('legacy','snapp')),
    package_name TEXT,
    package_source_name TEXT,
    active_version_id UUID,
    entry_url TEXT,
    icon_url TEXT,
    screenshots JSONB NOT NULL DEFAULT '[]',
    config_snapshot JSONB,
    author TEXT,
    size_configs JSONB NOT NULL DEFAULT '[{"row":1,"col":2,"name":"2x1","id":"2x1"}]',
    default_size_id TEXT NOT NULL DEFAULT '2x1',
    support_icon_mode BOOLEAN NOT NULL DEFAULT false,
    support_app_mode BOOLEAN NOT NULL DEFAULT false,
    app_icon JSONB,
    app_icon_url TEXT,
    page_paths JSONB,
    tags TEXT[] NOT NULL DEFAULT '{}',
    sort_order INTEGER NOT NULL DEFAULT 0,
    settings_schema JSONB NOT NULL DEFAULT '[]',
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX apps_live ON apps (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER apps_updated_at BEFORE UPDATE ON apps
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE app_versions (
    id UUID PRIMARY KEY,
    app_id UUID REFERENCES apps(id) ON DELETE CASCADE NOT NULL,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    version TEXT NOT NULL,
    package_name TEXT NOT NULL,
    package_key TEXT NOT NULL,
    package_url TEXT NOT NULL,
    entry_file_name TEXT NOT NULL,
    entry_url TEXT NOT NULL,
    icon_url TEXT,
    app_icon JSONB,
    app_icon_url TEXT,
    page_paths JSONB,
    screenshots JSONB NOT NULL DEFAULT '[]',
    active BOOLEAN NOT NULL DEFAULT false,
    config_snapshot JSONB NOT NULL DEFAULT '{}',
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ,
    UNIQUE (app_id, version)
);
CREATE INDEX app_versions_live ON app_versions (created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER app_versions_updated_at BEFORE UPDATE ON app_versions
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE admin_desktop_configs (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    config JSONB NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT false,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX admin_desktop_configs_live ON admin_desktop_configs (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER admin_desktop_configs_updated_at BEFORE UPDATE ON admin_desktop_configs
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE user_desktop_configs (
    id UUID PRIMARY KEY,
    user_id UUID REFERENCES users(id) ON DELETE CASCADE NOT NULL,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    config JSONB NOT NULL,
    is_default BOOLEAN NOT NULL DEFAULT false,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX user_desktop_configs_live ON user_desktop_configs (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER user_desktop_configs_updated_at BEFORE UPDATE ON user_desktop_configs
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE user_config_limits (
    id UUID PRIMARY KEY,
    role_id UUID REFERENCES roles(id) ON DELETE CASCADE,
    max_desktop_configs INTEGER NOT NULL DEFAULT 5 CHECK (max_desktop_configs >= 0),
    max_sync_backups INTEGER NOT NULL DEFAULT 10 CHECK (max_sync_backups >= 0),
    max_sync_bytes BIGINT NOT NULL DEFAULT 5242880 CHECK (max_sync_bytes >= 0),
    extra JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX user_config_limits_live ON user_config_limits (created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER user_config_limits_updated_at BEFORE UPDATE ON user_config_limits
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE theme_categories (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    is_active BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX theme_categories_live ON theme_categories (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER theme_categories_updated_at BEFORE UPDATE ON theme_categories
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE wallpaper_categories (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    is_active BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX wallpaper_categories_live ON wallpaper_categories (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER wallpaper_categories_updated_at BEFORE UPDATE ON wallpaper_categories
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE theme_configs (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    light_config JSONB NOT NULL,
    dark_config JSONB,
    preview_images JSONB NOT NULL DEFAULT '[]',
    category_id UUID REFERENCES theme_categories(id) ON DELETE SET NULL,
    is_active BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX theme_configs_live ON theme_configs (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER theme_configs_updated_at BEFORE UPDATE ON theme_configs
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE wallpapers (
    id UUID PRIMARY KEY,
    wallpaper_type TEXT NOT NULL CHECK (wallpaper_type IN ('image','gradient','application')),
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    author TEXT,
    url TEXT,
    css TEXT,
    source_key TEXT,
    image_resource_id UUID REFERENCES resources(id) ON DELETE SET NULL,
    thumbnail_resource_id UUID REFERENCES resources(id) ON DELETE SET NULL,
    application JSONB,
    category_id UUID REFERENCES wallpaper_categories(id) ON DELETE SET NULL,
    is_active BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX wallpapers_live ON wallpapers (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER wallpapers_updated_at BEFORE UPDATE ON wallpapers
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE website_collections (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    mode TEXT NOT NULL DEFAULT 'manual' CHECK (mode IN ('manual','dynamic')),
    filter_rules JSONB NOT NULL DEFAULT '{}',
    enabled BOOLEAN NOT NULL DEFAULT true,
    is_public BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX website_collections_live ON website_collections (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER website_collections_updated_at BEFORE UPDATE ON website_collections
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE app_collections (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    mode TEXT NOT NULL DEFAULT 'manual' CHECK (mode IN ('manual','dynamic')),
    filter_rules JSONB NOT NULL DEFAULT '{}',
    enabled BOOLEAN NOT NULL DEFAULT true,
    is_public BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX app_collections_live ON app_collections (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER app_collections_updated_at BEFORE UPDATE ON app_collections
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE wallpaper_collections (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    mode TEXT NOT NULL DEFAULT 'manual' CHECK (mode IN ('manual','dynamic')),
    filter_rules JSONB NOT NULL DEFAULT '{}',
    enabled BOOLEAN NOT NULL DEFAULT true,
    is_public BOOLEAN NOT NULL DEFAULT true,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    updated_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX wallpaper_collections_live ON wallpaper_collections (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER wallpaper_collections_updated_at BEFORE UPDATE ON wallpaper_collections
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE search_engines (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    description TEXT,
    search_url TEXT NOT NULL,
    suggest_url TEXT,
    jsonp_code TEXT NOT NULL DEFAULT '',
    is_enabled BOOLEAN NOT NULL DEFAULT true,
    icon TEXT,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX search_engines_live ON search_engines (sort_order, created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER search_engines_updated_at BEFORE UPDATE ON search_engines
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE search_providers (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    display_name TEXT NOT NULL,
    provider_type TEXT NOT NULL,
    base_url TEXT,
    config JSONB NOT NULL DEFAULT '{}',
    enabled BOOLEAN NOT NULL DEFAULT true,
    is_default BOOLEAN NOT NULL DEFAULT false,
    usage_count BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX search_providers_live ON search_providers (created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER search_providers_updated_at BEFORE UPDATE ON search_providers
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE TABLE user_data_syncs (
    id UUID PRIMARY KEY,
    user_id UUID REFERENCES users(id) ON DELETE CASCADE NOT NULL,
    name TEXT NOT NULL CHECK (btrim(name) <> ''),
    payload JSONB NOT NULL,
    byte_size BIGINT NOT NULL DEFAULT 0,
    item_count INTEGER NOT NULL DEFAULT 0,
    plugin_summary JSONB NOT NULL DEFAULT '[]',
    last_synced_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ
);
CREATE INDEX user_data_syncs_live ON user_data_syncs (created_at DESC) WHERE deleted_at IS NULL;
CREATE TRIGGER user_data_syncs_updated_at BEFORE UPDATE ON user_data_syncs
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

ALTER TABLE apps ADD CONSTRAINT apps_active_version_fk FOREIGN KEY (active_version_id)
    REFERENCES app_versions(id) ON DELETE SET NULL DEFERRABLE INITIALLY DEFERRED;
CREATE UNIQUE INDEX app_versions_one_active ON app_versions(app_id) WHERE active AND deleted_at IS NULL;
CREATE UNIQUE INDEX apps_package ON apps(package_name) WHERE package_name IS NOT NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX desktop_one_active ON admin_desktop_configs(is_active) WHERE is_active AND deleted_at IS NULL;
CREATE UNIQUE INDEX desktop_user_default ON user_desktop_configs(user_id) WHERE is_default AND deleted_at IS NULL;
CREATE UNIQUE INDEX search_provider_default ON search_providers(is_default) WHERE is_default AND deleted_at IS NULL;
CREATE UNIQUE INDEX limits_global ON user_config_limits((true)) WHERE role_id IS NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX limits_role ON user_config_limits(role_id) WHERE role_id IS NOT NULL AND deleted_at IS NULL;
CREATE UNIQUE INDEX wallpapers_live_source ON wallpapers(source_key) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX websites_live_url ON websites(url) WHERE deleted_at IS NULL;
CREATE INDEX backups_by_user ON user_data_syncs(user_id, last_synced_at DESC) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX website_tags_live_name ON website_tags(lower(name)) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX search_engines_live_name ON search_engines(lower(name)) WHERE deleted_at IS NULL;
CREATE UNIQUE INDEX search_providers_live_name ON search_providers(lower(name)) WHERE deleted_at IS NULL;

CREATE TABLE website_tag_links (
    website_id UUID REFERENCES websites(id) ON DELETE CASCADE,
    tag_id UUID REFERENCES website_tags(id) ON DELETE CASCADE,
    PRIMARY KEY (website_id, tag_id)
);
CREATE INDEX sites_by_tag ON website_tag_links(tag_id,website_id);
CREATE TABLE app_resources (
    app_id UUID REFERENCES apps(id) ON DELETE CASCADE,
    resource_id UUID REFERENCES resources(id) ON DELETE CASCADE,
    kind TEXT CHECK (kind IN ('file','preview')),
    sort_order INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (app_id,resource_id,kind)
);
CREATE TABLE app_version_files (
    version_id UUID REFERENCES app_versions(id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL,
    resource_id UUID NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('file','preview')),
    sort_order INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (version_id,relative_path)
);

CREATE TABLE app_collection_items (
    collection_id UUID REFERENCES app_collections(id) ON DELETE CASCADE,
    app_id UUID REFERENCES apps(id) ON DELETE CASCADE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (collection_id,app_id)
);

CREATE TABLE website_collection_items (
    collection_id UUID REFERENCES website_collections(id) ON DELETE CASCADE,
    website_id UUID REFERENCES websites(id) ON DELETE CASCADE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (collection_id,website_id)
);

CREATE TABLE wallpaper_collection_items (
    collection_id UUID REFERENCES wallpaper_collections(id) ON DELETE CASCADE,
    wallpaper_id UUID REFERENCES wallpapers(id) ON DELETE CASCADE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (collection_id,wallpaper_id)
);
