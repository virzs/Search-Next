//! 密码哈希在阻塞线程池中计算。JWT 签名与过期校验在此完成，账号状态、会话撤销和权限由服务层检查。

use std::{
    num::NonZeroU64,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, anyhow};
use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::SaltString,
};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::new_id;

/// 密码匹配结果。仅在验证成功且存储格式或参数过时时，调用方才应写回新哈希。
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyOutcome {
    pub valid: bool,
    pub needs_rehash: bool,
}

/// 在阻塞线程池中使用随机盐和 Argon2id 生成可存储的密码哈希。
pub async fn hash_password(plain: &str) -> Result<String> {
    let plain = plain.to_owned();
    tokio::task::spawn_blocking(move || hash_sync(&plain)).await?
}

/// 生成包含算法、参数和盐的 PHC 字符串，供后续验证和参数升级。
fn hash_sync(plain: &str) -> Result<String> {
    Argon2::default()
        .hash_password(plain.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|hash| hash.to_string())
        .map_err(|e| anyhow!("Password hashing failed: {e}"))
}

/// 在阻塞线程池中验证现有哈希，分别报告密码是否匹配及是否需要升级。
pub async fn verify_password(plain: &str, stored: &str) -> Result<VerifyOutcome> {
    let (plain, stored) = (plain.to_owned(), stored.to_owned());
    tokio::task::spawn_blocking(move || verify_sync(&plain, &stored)).await?
}

/// 按哈希前缀识别旧 bcrypt 记录。对 Argon2 记录同时比较算法、版本及成本参数。
fn verify_sync(plain: &str, stored: &str) -> Result<VerifyOutcome> {
    if ["$2a$", "$2b$", "$2y$"]
        .iter()
        .any(|prefix| stored.starts_with(prefix))
    {
        let valid = bcrypt::verify(plain, stored)?;
        return Ok(VerifyOutcome {
            valid,
            needs_rehash: valid,
        });
    }
    let hash =
        PasswordHash::new(stored).map_err(|e| anyhow!("Invalid stored password hash: {e}"))?;
    let valid = match Argon2::default().verify_password(plain.as_bytes(), &hash) {
        Ok(()) => true,
        Err(argon2::password_hash::Error::Password) => false,
        Err(e) => return Err(anyhow!("Password verification failed: {e}")),
    };
    let params = Params::default();
    // 只有正确的明文才能生成替代哈希。算法相同但成本参数过期也需要升级。
    let needs_rehash = valid
        && (hash.algorithm != Algorithm::Argon2id.ident()
            || hash.version != Some(Version::V0x13.into())
            || hash.params.get_decimal("m") != Some(params.m_cost())
            || hash.params.get_decimal("t") != Some(params.t_cost())
            || hash.params.get_decimal("p") != Some(params.p_cost()));
    Ok(VerifyOutcome {
        valid,
        needs_rehash,
    })
}

/// JWT 的用途标记。刷新凭据走独立的 Redis 轮换流程。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TokenType {
    Access,
}

/// 访问令牌声明。`sub` 指定账号，`session_version` 用于整批撤销，`jti` 用于单个令牌的黑名单。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessClaims {
    pub sub: Uuid,
    /// 签发时的账号会话版本。改密或撤销后，旧版本令牌即使验签成功也会被拒绝。
    pub session_version: i32,
    pub token_type: TokenType,
    /// 签发时刻的 Unix 秒数，和 exp 使用同一时间单位。
    pub iat: u64,
    pub exp: u64,
    /// 单个访问令牌的唯一标识，登出时用它撤销当前令牌。
    pub jti: Uuid,
}

/// 持有 HS256 密钥和访问令牌的有效期，可在各请求间共享。
#[derive(Clone)]
pub struct JwtManager {
    signing: EncodingKey,
    verification: DecodingKey,
    access_ttl: NonZeroU64,
}

impl JwtManager {
    /// 使用同一密钥构造签名器和验签器，有效期以非零秒数表示。
    pub fn new(secret: &str, access_ttl: NonZeroU64) -> Self {
        Self {
            signing: EncodingKey::from_secret(secret.as_bytes()),
            verification: DecodingKey::from_secret(secret.as_bytes()),
            access_ttl,
        }
    }

    /// 将用户和当前会话版本签入令牌，以 Unix 秒记录签发及过期时间，每次签发独立的 UUIDv7 标识。
    pub fn issue_access(&self, sub: Uuid, session_version: i32) -> Result<String> {
        Ok(self.issue_identified(sub, session_version)?.0)
    }

    /// 签发时一并返回撤销标识，便于会话服务原子登记凭据，避免再次解码。
    pub fn issue_identified(&self, sub: Uuid, session_version: i32) -> Result<(String, Uuid)> {
        let iat = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let exp = iat
            .checked_add(self.access_ttl.get())
            .ok_or_else(|| anyhow!("Access token expiry exceeds supported range"))?;
        let claims = AccessClaims {
            sub,
            session_version,
            token_type: TokenType::Access,
            iat,
            exp,
            jti: new_id(),
        };
        Ok((
            encode(
                &Header::new(jsonwebtoken::Algorithm::HS256),
                &claims,
                &self.signing,
            )?,
            claims.jti,
        ))
    }

    /// 限定 HS256 并校验过期时间，成功后交由认证提取器核对会话状态。
    pub fn verify_access(&self, token: &str) -> jsonwebtoken::errors::Result<AccessClaims> {
        let mut validation = Validation::new(jsonwebtoken::Algorithm::HS256);
        validation.leeway = 0;
        let claims = decode::<AccessClaims>(token, &self.verification, &validation)?.claims;
        if claims.exp <= jsonwebtoken::get_current_timestamp() {
            return Err(jsonwebtoken::errors::ErrorKind::ExpiredSignature.into());
        }
        Ok(claims)
    }
}

macro_rules! permissions {
    ($( $variant:ident => ($code:literal, $group:literal, $name:literal) ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        /// 历史语义权限，用于将已有角色迁移到接口权限目录。
        pub enum PermissionCode { $( #[doc = $name] $variant ),+ }
        impl PermissionCode {
            /// 历史代码及分组名称，供迁移时识别旧内置节点。
            pub const ALL: &'static [(Self, &'static str, &'static str)] = &[$((Self::$variant,$group,$name)),+];
            /// 返回旧版本存储在权限表中的代码。
            pub const fn as_str(self) -> &'static str { match self { $(Self::$variant => $code),+ } }
        }
    }
}
permissions! {
    OauthManage => ("system.oauth.manage","system","管理 OAuth 身份提供商"),
    SystemMetaRead => ("system.meta.read","system","查看系统信息"),
    ProjectManage => ("system.project.manage","system","管理项目配置"),
    LegalManage => ("system.legal.manage","system","管理协议修订"),
    NoticeManage => ("system.notice.manage","system","管理公告"),
    MessageSend => ("system.message.send","system","发送站内消息"),
    VersionManage => ("system.version.manage","system","管理版本与发布"),
    EmailSend => ("system.email.send","system","发送邮件"),
    UserRead => ("user.read","users","查看用户"),
    UserWrite => ("user.write","users","管理用户"),
    RoleManage => ("role.manage","rbac","管理角色"),
    PermissionManage => ("permission.manage","rbac","管理权限树"),
    ResourceRead => ("resource.read","resource","查看资源"),
    ResourceWrite => ("resource.write","resource","上传与处理资源"),
    ResourceDelete => ("resource.delete","resource","删除与清理资源"),
    WebsiteManage => ("website.manage","tabs","管理网站"),
    WallpaperManage => ("wallpaper.manage","tabs","管理壁纸"),
    AppManage => ("app.manage","tabs","管理应用"),
    DesktopManage => ("desktop.manage","tabs","管理桌面配置"),
    ThemeManage => ("desktop.theme.manage","tabs","管理主题"),
    LimitManage => ("desktop.limit.manage","tabs","管理用户配额"),
    SearchEngineManage => ("search.engine.manage","tabs","管理搜索引擎"),
    SearchProviderManage => ("search.provider.manage","tabs","管理搜索提供商"),
    BackupManage => ("tabs.sync.manage","tabs","管理用户备份"),
    AiManage => ("ai.manage","ai","管理 AI 服务"),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn passwords_verify_and_legacy_hashes_require_upgrade() {
        let hash = hash_password("secret").await.unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert_eq!(
            verify_password("secret", &hash).await.unwrap(),
            VerifyOutcome {
                valid: true,
                needs_rehash: false
            }
        );
        assert!(!verify_password("wrong", &hash).await.unwrap().valid);
        let legacy = bcrypt::hash("secret", 4).unwrap();
        for prefix in ["$2a$", "$2b$", "$2y$"] {
            let stored = format!("{prefix}{}", &legacy[4..]);
            assert_eq!(
                verify_password("secret", &stored).await.unwrap(),
                VerifyOutcome {
                    valid: true,
                    needs_rehash: true
                }
            );
            assert_eq!(
                verify_password("wrong", &stored).await.unwrap(),
                VerifyOutcome {
                    valid: false,
                    needs_rehash: false
                }
            );
        }
    }

    #[test]
    fn access_tokens_verify_claims_signature_and_expiry() {
        let manager = JwtManager::new("test-secret", NonZeroU64::new(900).unwrap());
        let user = new_id();
        let token = manager.issue_access(user, 3).unwrap();
        let mut claims = manager.verify_access(&token).unwrap();
        assert_eq!(
            (claims.sub, claims.session_version, claims.token_type),
            (user, 3, TokenType::Access)
        );
        assert_eq!(claims.exp - claims.iat, 900);
        assert_eq!(claims.jti.get_version_num(), 7);
        assert!(
            JwtManager::new("other-key", manager.access_ttl)
                .verify_access(&token)
                .is_err()
        );
        claims.exp = 1;
        let expired = encode(&Header::default(), &claims, &manager.signing).unwrap();
        assert!(manager.verify_access(&expired).is_err());
    }
}
