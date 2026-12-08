//! 在同一事务中初始化权限树、内置角色、默认项目和渐变壁纸，同时迁移旧的资源权限关联。

use crate::{
    entities::{projects, wallpapers},
    statement,
};
use sea_orm::sea_query::{Expr, OnConflict, Query};
use sn_core::new_id;
use sqlx::{Connection, PgConnection};

/// 使用事务级咨询锁串行执行种子初始化，使多个服务实例可以安全地重复启动。
pub async fn initialize<F: Future<Output = anyhow::Result<()>> + Send>(
    connection: &mut PgConnection,
    catalog: Option<&crate::route_permissions::Catalog>,
    before_commit: impl FnOnce(Vec<uuid::Uuid>) -> F + Send,
) -> anyhow::Result<bool> {
    let mut tx = connection.begin().await?;
    // 种子数据与身份写入共用事务级咨询锁，多实例启动时依次检查并初始化。
    sqlx::query("SELECT pg_advisory_xact_lock(5152001)")
        .execute(&mut *tx)
        .await?;
    let mut changed = false;
    for (code, name, super_admin) in [
        ("system_admin", "系统管理员", true),
        ("user", "普通用户", false),
    ] {
        // 内置角色按活跃角色的局部唯一索引去重，重新启动时保留原有角色及授权。
        changed |= sqlx::query(
            "
            INSERT INTO roles(id, code, name, is_system, is_super_admin)
            VALUES($1,$2,$3,true,$4) ON CONFLICT (code)
            WHERE deleted_at IS NULL DO NOTHING
        ",
        )
        .bind(new_id())
        .bind(code)
        .bind(name)
        .bind(super_admin)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
    }
    // 新安装也须先有普通角色，再向它授予首次出现的用户端接口。
    let (directory_changed, affected) = match catalog {
        Some(catalog) => crate::route_permissions::sync(&mut tx, catalog).await?,
        None => (false, vec![]),
    };
    changed |= directory_changed;
    statement::build(
        statement::insert(
            projects::Entity,
            [(projects::Column::Id, Expr::value(new_id()))],
        )
        .on_conflict(OnConflict::new().do_nothing().to_owned()),
    )
    .execute(&mut *tx)
    .await?;
    for (order,(key,name,description,css)) in [
("system-gradient-aurora","极光","深色极光渐变背景","radial-gradient(80% 70% at 15% 20%, rgba(0, 199, 190, 0.70) 0%, rgba(0, 0, 0, 0) 65%), radial-gradient(80% 70% at 85% 15%, rgba(10, 132, 255, 0.62) 0%, rgba(0, 0, 0, 0) 60%), radial-gradient(90% 80% at 55% 92%, rgba(255, 45, 85, 0.55) 0%, rgba(0, 0, 0, 0) 62%), linear-gradient(135deg, #0b0b10 0%, #111325 40%, #0b1220 100%)"),
("system-gradient-skylight","天光","轻盈的蓝紫色天光渐变","radial-gradient(120% 90% at 20% 10%, rgba(90, 200, 250, 0.85) 0%, rgba(10, 132, 255, 0.0) 55%), radial-gradient(100% 80% at 90% 30%, rgba(88, 86, 214, 0.55) 0%, rgba(88, 86, 214, 0) 60%), linear-gradient(135deg, rgba(242, 242, 247, 1) 0%, rgba(224, 235, 255, 1) 55%, rgba(236, 232, 255, 1) 100%)"),
("system-gradient-sunset","落日","温暖的橙粉色落日渐变","radial-gradient(110% 90% at 15% 25%, rgba(255, 159, 10, 0.80) 0%, rgba(255, 159, 10, 0) 55%), radial-gradient(120% 100% at 85% 20%, rgba(255, 45, 85, 0.70) 0%, rgba(255, 45, 85, 0) 60%), linear-gradient(135deg, rgba(255, 250, 245, 1) 0%, rgba(255, 231, 220, 1) 60%, rgba(255, 220, 236, 1) 100%)"),
("system-gradient-lime","青柠","清新的青绿色渐变背景","radial-gradient(110% 90% at 20% 20%, rgba(48, 209, 88, 0.70) 0%, rgba(48, 209, 88, 0) 55%), radial-gradient(120% 90% at 80% 30%, rgba(0, 199, 190, 0.55) 0%, rgba(0, 199, 190, 0) 60%), linear-gradient(135deg, rgba(245, 255, 252, 1) 0%, rgba(226, 255, 243, 1) 55%, rgba(224, 248, 255, 1) 100%)"),
("system-gradient-mist","雾白","柔和克制的灰白渐变","radial-gradient(120% 90% at 25% 20%, rgba(255, 255, 255, 0.80) 0%, rgba(255, 255, 255, 0) 55%), radial-gradient(120% 90% at 85% 35%, rgba(199, 199, 204, 0.55) 0%, rgba(199, 199, 204, 0) 60%), linear-gradient(135deg, rgba(242, 242, 247, 1) 0%, rgba(232, 232, 236, 1) 100%)")
].into_iter().enumerate() {
        use wallpapers::Column as W;
        // 已软删除的内置壁纸也算已初始化，重启时不能重新创建同一来源。
        let known=Query::select().expr(Expr::value(1)).from(wallpapers::Entity).and_where(Expr::col(W::SourceKey).eq(key)).to_owned();
        let data=Query::select().expr(Expr::value(new_id())).expr(Expr::value(key)).expr(Expr::value("gradient")).expr(Expr::value(name))
            .expr(Expr::value(description)).expr(Expr::value(css)).expr(Expr::value(order as i32)).and_where(Expr::exists(known).not()).to_owned();
        let mut insert=Query::insert();insert.into_table(wallpapers::Entity).columns([W::Id,W::SourceKey,W::WallpaperType,W::Name,W::Description,W::Css,W::SortOrder])
            .select_from(data).expect("默认壁纸列与投影匹配").on_conflict(OnConflict::new().do_nothing().to_owned());
        statement::build(&insert).execute(&mut *tx).await?;
    }
    if changed {
        before_commit(affected).await?;
    }
    tx.commit().await?;
    Ok(changed)
}
