//! 服务端凭据的派生与认证加密。OAuth 客户端与用户 AI 密钥使用独立的派生域。

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, Tag, aead::AeadInPlace};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use sn_core::error::AppError;

/// 从部署密钥派生各用途的密钥。密钥材料只在内存中使用。
pub struct InstallationKey([u8; 32]);

impl InstallationKey {
    /// 保持既有主密钥计算顺序，先输入可选 AI_SECRET_KEY，再输入 JWT_SECRET。
    pub fn new(ai: Option<&str>, jwt: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(ai.unwrap_or_default().as_bytes());
        hash.update(jwt.as_bytes());
        Self(hash.finalize().into())
    }

    /// 个人 AI 密钥独立派生，隔离 OAuth 和其他安装凭据。
    pub(crate) fn user_ai_cipher(&self) -> SecretCipher {
        SecretCipher(self.derive(b"ai:user-key:v1"))
    }
    /// 使用 OAuth 专属用途标签派生 AES 密钥，使两个域中的密文不能互换。
    pub fn oauth_client_cipher(&self) -> SecretCipher {
        SecretCipher(self.derive(b"search-next/oauth/client-secret-aes-gcm/v1"))
    }

    fn derive(&self, domain: &[u8]) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.0).expect("32-byte HMAC key");
        mac.update(domain);
        mac.finalize().into_bytes().into()
    }
}

/// 已绑定用途的 AES-256-GCM 密钥，读写现有 v1 密文信封。
#[derive(Clone)]
pub struct SecretCipher([u8; 32]);

impl SecretCipher {
    /// 为每次非空输入生成新的 96 位随机 nonce，分开编码认证标签和密文，保留格式版本。
    pub fn encrypt(&self, value: &str) -> Result<String, AppError> {
        if value.is_empty() {
            return Ok(String::new());
        }
        let mut iv = [0u8; 12];
        // 同一 AES-GCM 密钥下每次加密都使用新的随机 nonce，认证标签在解密成功前必须通过校验。
        OsRng.fill_bytes(&mut iv);
        let mut bytes = value.as_bytes().to_vec();
        let tag = Aes256Gcm::new((&self.0).into())
            .encrypt_in_place_detached(Nonce::from_slice(&iv), b"", &mut bytes)
            .map_err(|_| AppError::Internal)?;
        Ok(format!(
            "v1:{}:{}:{}",
            B64.encode(iv),
            B64.encode(tag),
            B64.encode(bytes)
        ))
    }
    /// 校验版本、分段与长度，并通过 GCM 认证后才将明文解析为字符串。
    pub fn decrypt(&self, stored: &str) -> Result<String, AppError> {
        if stored.is_empty() {
            return Ok(String::new());
        }
        let mut fields = stored.split(':');
        if fields.next() != Some("v1") {
            return Err(AppError::Internal);
        }
        let mut part = || {
            B64.decode(fields.next().ok_or(AppError::Internal)?)
                .map_err(|_| AppError::Internal)
        };
        let iv = part()?;
        let tag = part()?;
        let mut bytes = part()?;
        if iv.len() != 12 || tag.len() != 16 || fields.next().is_some() {
            return Err(AppError::Internal);
        }
        Aes256Gcm::new((&self.0).into())
            .decrypt_in_place_detached(
                Nonce::from_slice(&iv),
                b"",
                &mut bytes,
                Tag::from_slice(&tag),
            )
            .map_err(|_| AppError::Internal)?;
        String::from_utf8(bytes).map_err(|_| AppError::Internal)
    }
}

/// 对短凭据完全遮蔽，较长凭据仅保留末四个字符，供管理列表辨认。
pub fn preview(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    if value.chars().count() < 9 {
        return "****".into();
    }
    let suffix: String = value
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("****{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_keys_are_isolated_from_oauth() {
        let root = InstallationKey::new(Some("installation"), "jwt");
        let user = root.user_ai_cipher();
        let ciphertext = user.encrypt("personal-key").unwrap();
        assert_eq!(user.decrypt(&ciphertext).unwrap(), "personal-key");
        assert!(root.oauth_client_cipher().decrypt(&ciphertext).is_err());
    }
}
