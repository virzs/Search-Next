//! 应用发布版本的 SeaORM 映射。

use sea_orm::entity::prelude::*;

/// 保存一次安装的运行入口与版本配置，供发布及回切使用。
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "app_versions")]
pub struct Model {
    /// 由应用分配的 UUIDv7 主键。
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    /// 对应的应用主键。
    pub app_id: Uuid,
    /// 业务名称。
    #[sea_orm(column_type = "Text")]
    pub name: String,
    /// 该记录关联的版本号。
    #[sea_orm(column_type = "Text")]
    pub version: String,
    /// 清单声明的应用包标识。
    #[sea_orm(column_type = "Text")]
    pub package_name: String,
    /// 应用包的存储键。
    #[sea_orm(column_type = "Text")]
    pub package_key: String,
    /// 原始应用包的访问地址。
    #[sea_orm(column_type = "Text")]
    pub package_url: String,
    /// 包内入口文件名。
    #[sea_orm(column_type = "Text")]
    pub entry_file_name: String,
    /// 当前版本入口文件的访问地址。
    #[sea_orm(column_type = "Text")]
    pub entry_url: String,
    /// 图标资源的访问地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub icon_url: Option<String>,
    /// 应用模式使用的图标配置。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub app_icon: Option<Json>,
    /// 应用模式的图标地址。
    #[sea_orm(column_type = "Text", nullable)]
    pub app_icon_url: Option<String>,
    /// 应用内部页面路径。
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub page_paths: Option<Json>,
    /// 应用包声明的截图资料。
    #[sea_orm(column_type = "JsonBinary")]
    pub screenshots: Json,
    /// 此版本是否已发布为当前版本。
    pub active: bool,
    /// 安装或发布时保留的清单快照。
    #[sea_orm(column_type = "JsonBinary")]
    pub config_snapshot: Json,
    /// 创建记录的用户标识。
    pub created_by: Option<Uuid>,
    /// 创建时间，省略时由 PostgreSQL 填写。
    pub created_at: DateTimeWithTimeZone,
    /// 最近一次更新记录的时间。
    pub updated_at: DateTimeWithTimeZone,
    /// 软删除时间，NULL 表示记录仍然有效。
    pub deleted_at: Option<DateTimeWithTimeZone>,
}

/// 该表的外键及可直接连接的反向关系。
#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    /// 通过 version_id 反查应用版本的包内文件。
    #[sea_orm(has_many = "super::app_version_files::Entity")]
    AppVersionFiles,
    /// 通过 app_id 关联应用目录。
    #[sea_orm(
        belongs_to = "super::apps::Entity",
        from = "Column::AppId",
        to = "super::apps::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Apps,
    /// 通过 created_by 关联本地用户账号。
    #[sea_orm(
        belongs_to = "super::users::Entity",
        from = "Column::CreatedBy",
        to = "super::users::Column::Id",
        on_update = "NoAction",
        on_delete = "SetNull"
    )]
    Users,
}

impl Related<super::app_version_files::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::AppVersionFiles.def()
    }
}

impl Related<super::apps::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Apps.def()
    }
}

impl Related<super::users::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Users.def()
    }
}

impl Related<super::resources::Entity> for Entity {
    fn to() -> RelationDef {
        super::app_version_files::Relation::Resources.def()
    }
    fn via() -> Option<RelationDef> {
        Some(super::app_version_files::Relation::AppVersions.def().rev())
    }
}

impl ActiveModelBehavior for ActiveModel {}

impl crate::orm::SoftDeleteEntity for Entity {
    const DELETED_AT: Column = Column::DeletedAt;
}
