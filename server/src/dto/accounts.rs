use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde::Serialize;
use utoipa::ToSchema;

use super::Id;

/// 账户角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// 管理员。
    Admin,
    /// 普通成员。
    Member,
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RoleVisitor;

        impl Visitor<'_> for RoleVisitor {
            type Value = Role;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("role string \"admin\" or \"member\"")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Role, E> {
                match value {
                    "admin" => Ok(Role::Admin),
                    "member" => Ok(Role::Member),
                    _ => Err(E::invalid_value(de::Unexpected::Str(value), &self)),
                }
            }
        }

        deserializer.deserialize_str(RoleVisitor)
    }
}

/// 用户账户的安全信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct User {
    /// 不透明且不可变的用户标识符。
    #[schema(value_type = Id)]
    pub user_id: String,
    /// 区分大小写的精确用户名。
    #[schema(min_length = 1, max_length = 64)]
    pub username: String,
    /// 账户角色。
    pub role: Role,
    /// 账户是否启用。
    pub enabled: bool,
}

impl<'de> Deserialize<'de> for User {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["user_id", "username", "role", "enabled"];
        struct UserVisitor;

        impl<'de> Visitor<'de> for UserVisitor {
            type Value = User;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed user object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<User, A::Error> {
                let mut user_id: Option<String> = None;
                let mut username: Option<String> = None;
                let mut role: Option<Role> = None;
                let mut enabled: Option<bool> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "user_id" => {
                            if user_id.is_some() {
                                return Err(de::Error::duplicate_field("user_id"));
                            }
                            user_id = Some(map.next_value()?);
                        }
                        "username" => {
                            if username.is_some() {
                                return Err(de::Error::duplicate_field("username"));
                            }
                            username = Some(map.next_value()?);
                        }
                        "role" => {
                            if role.is_some() {
                                return Err(de::Error::duplicate_field("role"));
                            }
                            role = Some(map.next_value()?);
                        }
                        "enabled" => {
                            if enabled.is_some() {
                                return Err(de::Error::duplicate_field("enabled"));
                            }
                            enabled = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(User {
                    user_id: user_id.ok_or_else(|| de::Error::missing_field("user_id"))?,
                    username: username.ok_or_else(|| de::Error::missing_field("username"))?,
                    role: role.ok_or_else(|| de::Error::missing_field("role"))?,
                    enabled: enabled.ok_or_else(|| de::Error::missing_field("enabled"))?,
                })
            }
        }

        deserializer.deserialize_map(UserVisitor)
    }
}

/// 用户账户列表响应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UserListResponse {
    /// 按用户名稳定升序排列的账户列表。
    pub users: Vec<User>,
}

impl<'de> Deserialize<'de> for UserListResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["users"];
        struct UserListResponseVisitor;

        impl<'de> Visitor<'de> for UserListResponseVisitor {
            type Value = UserListResponse;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed user list object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<UserListResponse, A::Error> {
                let mut users: Option<Vec<User>> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "users" => {
                            if users.is_some() {
                                return Err(de::Error::duplicate_field("users"));
                            }
                            users = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(UserListResponse {
                    users: users.ok_or_else(|| de::Error::missing_field("users"))?,
                })
            }
        }

        deserializer.deserialize_map(UserListResponseVisitor)
    }
}

/// 账号登录请求。
#[derive(Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    /// 用户名。
    #[schema(min_length = 1, max_length = 64)]
    pub username: String,
    /// 密码（明文仅用于本次请求校验，服务端不会保存）。
    #[schema(min_length = 8, max_length = 128)]
    pub password: String,
}

impl fmt::Debug for LoginRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoginRequest")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl<'de> Deserialize<'de> for LoginRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["username", "password"];
        struct LoginRequestVisitor;

        impl<'de> Visitor<'de> for LoginRequestVisitor {
            type Value = LoginRequest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed login object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<LoginRequest, A::Error> {
                let mut username: Option<String> = None;
                let mut password: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "username" => {
                            if username.is_some() {
                                return Err(de::Error::duplicate_field("username"));
                            }
                            username = Some(map.next_value()?);
                        }
                        "password" => {
                            if password.is_some() {
                                return Err(de::Error::duplicate_field("password"));
                            }
                            password = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(LoginRequest {
                    username: username.ok_or_else(|| de::Error::missing_field("username"))?,
                    password: password.ok_or_else(|| de::Error::missing_field("password"))?,
                })
            }
        }

        deserializer.deserialize_map(LoginRequestVisitor)
    }
}

/// 账号登录响应。
#[derive(Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LoginResponse {
    /// 64 位小写十六进制不透明访问令牌。
    #[schema(min_length = 64, max_length = 64)]
    pub access_token: String,
    /// 会话有效期，单位为秒，签发时固定为 604800。
    pub expires_in: u64,
    /// 登录账号的安全信息。
    pub user: User,
}

impl fmt::Debug for LoginResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoginResponse")
            .field("access_token", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .field("user", &self.user)
            .finish()
    }
}

impl<'de> Deserialize<'de> for LoginResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["access_token", "expires_in", "user"];
        struct LoginResponseVisitor;

        impl<'de> Visitor<'de> for LoginResponseVisitor {
            type Value = LoginResponse;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed login response object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<LoginResponse, A::Error> {
                let mut access_token: Option<String> = None;
                let mut expires_in: Option<u64> = None;
                let mut user: Option<User> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "access_token" => {
                            if access_token.is_some() {
                                return Err(de::Error::duplicate_field("access_token"));
                            }
                            access_token = Some(map.next_value()?);
                        }
                        "expires_in" => {
                            if expires_in.is_some() {
                                return Err(de::Error::duplicate_field("expires_in"));
                            }
                            expires_in = Some(map.next_value()?);
                        }
                        "user" => {
                            if user.is_some() {
                                return Err(de::Error::duplicate_field("user"));
                            }
                            user = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(LoginResponse {
                    access_token: access_token
                        .ok_or_else(|| de::Error::missing_field("access_token"))?,
                    expires_in: expires_in
                        .ok_or_else(|| de::Error::missing_field("expires_in"))?,
                    user: user.ok_or_else(|| de::Error::missing_field("user"))?,
                })
            }
        }

        deserializer.deserialize_map(LoginResponseVisitor)
    }
}

/// 修改当前账号密码请求。
#[derive(Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangePasswordRequest {
    /// 当前密码。
    pub current_password: String,
    /// 新密码。
    #[schema(min_length = 8, max_length = 128)]
    pub new_password: String,
}

impl fmt::Debug for ChangePasswordRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChangePasswordRequest")
            .field("current_password", &"<redacted>")
            .field("new_password", &"<redacted>")
            .finish()
    }
}

impl<'de> Deserialize<'de> for ChangePasswordRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["current_password", "new_password"];
        struct ChangePasswordRequestVisitor;

        impl<'de> Visitor<'de> for ChangePasswordRequestVisitor {
            type Value = ChangePasswordRequest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed password change object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<ChangePasswordRequest, A::Error> {
                let mut current_password: Option<String> = None;
                let mut new_password: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "current_password" => {
                            if current_password.is_some() {
                                return Err(de::Error::duplicate_field("current_password"));
                            }
                            current_password = Some(map.next_value()?);
                        }
                        "new_password" => {
                            if new_password.is_some() {
                                return Err(de::Error::duplicate_field("new_password"));
                            }
                            new_password = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(ChangePasswordRequest {
                    current_password: current_password
                        .ok_or_else(|| de::Error::missing_field("current_password"))?,
                    new_password: new_password
                        .ok_or_else(|| de::Error::missing_field("new_password"))?,
                })
            }
        }

        deserializer.deserialize_map(ChangePasswordRequestVisitor)
    }
}

/// 创建账号请求。
#[derive(Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UserCreateRequest {
    /// 用户名。
    #[schema(min_length = 1, max_length = 64)]
    pub username: String,
    /// 初始密码。
    #[schema(min_length = 8, max_length = 128)]
    pub password: String,
    /// 账户角色。
    pub role: Role,
}

impl fmt::Debug for UserCreateRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserCreateRequest")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("role", &self.role)
            .finish()
    }
}

impl<'de> Deserialize<'de> for UserCreateRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["username", "password", "role"];
        struct UserCreateRequestVisitor;

        impl<'de> Visitor<'de> for UserCreateRequestVisitor {
            type Value = UserCreateRequest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed account create object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<UserCreateRequest, A::Error> {
                let mut username: Option<String> = None;
                let mut password: Option<String> = None;
                let mut role: Option<Role> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "username" => {
                            if username.is_some() {
                                return Err(de::Error::duplicate_field("username"));
                            }
                            username = Some(map.next_value()?);
                        }
                        "password" => {
                            if password.is_some() {
                                return Err(de::Error::duplicate_field("password"));
                            }
                            password = Some(map.next_value()?);
                        }
                        "role" => {
                            if role.is_some() {
                                return Err(de::Error::duplicate_field("role"));
                            }
                            role = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(UserCreateRequest {
                    username: username.ok_or_else(|| de::Error::missing_field("username"))?,
                    password: password.ok_or_else(|| de::Error::missing_field("password"))?,
                    role: role.ok_or_else(|| de::Error::missing_field("role"))?,
                })
            }
        }

        deserializer.deserialize_map(UserCreateRequestVisitor)
    }
}

/// 更新账号请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UserUpdateRequest {
    /// 新的账户角色；省略表示不修改，显式 null 无效。
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub role: Option<Role>,
    /// 新的启用状态；省略表示不修改，显式 null 无效。
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub enabled: Option<bool>,
}

impl<'de> Deserialize<'de> for UserUpdateRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["role", "enabled"];
        struct UserUpdateRequestVisitor;

        impl<'de> Visitor<'de> for UserUpdateRequestVisitor {
            type Value = UserUpdateRequest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed account update object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<UserUpdateRequest, A::Error> {
                let mut role: Option<Role> = None;
                let mut role_present = false;
                let mut enabled: Option<bool> = None;
                let mut enabled_present = false;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "role" => {
                            if role_present {
                                return Err(de::Error::duplicate_field("role"));
                            }
                            role_present = true;
                            role = Some(map.next_value()?);
                        }
                        "enabled" => {
                            if enabled_present {
                                return Err(de::Error::duplicate_field("enabled"));
                            }
                            enabled_present = true;
                            enabled = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(UserUpdateRequest { role, enabled })
            }
        }

        deserializer.deserialize_map(UserUpdateRequestVisitor)
    }
}

/// 重置账号密码请求。
#[derive(Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResetPasswordRequest {
    /// 新密码。
    #[schema(min_length = 8, max_length = 128)]
    pub new_password: String,
}

impl fmt::Debug for ResetPasswordRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResetPasswordRequest")
            .field("new_password", &"<redacted>")
            .finish()
    }
}

impl<'de> Deserialize<'de> for ResetPasswordRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        const FIELDS: &[&str] = &["new_password"];
        struct ResetPasswordRequestVisitor;

        impl<'de> Visitor<'de> for ResetPasswordRequestVisitor {
            type Value = ResetPasswordRequest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed password reset object")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<ResetPasswordRequest, A::Error> {
                let mut new_password: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "new_password" => {
                            if new_password.is_some() {
                                return Err(de::Error::duplicate_field("new_password"));
                            }
                            new_password = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), FIELDS)),
                    }
                }
                Ok(ResetPasswordRequest {
                    new_password: new_password
                        .ok_or_else(|| de::Error::missing_field("new_password"))?,
                })
            }
        }

        deserializer.deserialize_map(ResetPasswordRequestVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_dtos_accept_only_closed_json_objects() {
        assert!(serde_json::from_str::<LoginRequest>(
            r#"{"username":"alice","password":"password1"}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<LoginRequest>(r#"["alice","password1"]"#).is_err());
        assert!(serde_json::from_str::<LoginRequest>(
            r#"{"username":"alice","password":"password1","extra":true}"#
        )
        .is_err());
        assert!(serde_json::from_str::<LoginRequest>(
            r#"{"username":"alice","password":"password1","username":"bob"}"#
        )
        .is_err());

        assert!(serde_json::from_str::<ChangePasswordRequest>(
            r#"{"current_password":"old-pass-1","new_password":"new-pass-1"}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<ChangePasswordRequest>(
            r#"["old-pass-1","new-pass-1"]"#
        )
        .is_err());

        assert!(serde_json::from_str::<UserCreateRequest>(
            r#"{"username":"alice","password":"password1","role":"admin"}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<UserCreateRequest>(
            r#"{"username":"alice","password":"password1","role":["admin"]}"#
        )
        .is_err());
        assert!(serde_json::from_str::<UserCreateRequest>(
            r#"{"username":"alice","password":"password1","role":{"admin":null}}"#
        )
        .is_err());
        assert!(serde_json::from_str::<UserCreateRequest>(
            r#"["alice","password1","admin"]"#
        )
        .is_err());

        assert!(serde_json::from_str::<UserUpdateRequest>(r#"{}"#).is_ok());
        assert!(serde_json::from_str::<UserUpdateRequest>(
            r#"{"role":"member","enabled":true}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<UserUpdateRequest>(r#"{"role":null}"#).is_err());
        assert!(serde_json::from_str::<UserUpdateRequest>(
            r#"{"role":"member","enabled":null}"#
        )
        .is_err());
        assert!(serde_json::from_str::<UserUpdateRequest>(r#"["member"]"#).is_err());
        assert!(serde_json::from_str::<UserUpdateRequest>(
            r#"{"role":"other"}"#
        )
        .is_err());

        assert!(serde_json::from_str::<ResetPasswordRequest>(
            r#"{"new_password":"new-pass-1"}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<ResetPasswordRequest>(r#"["new-pass-1"]"#).is_err());

        assert!(serde_json::from_str::<User>(
            r#"["id","alice","admin",true]"#
        )
        .is_err());
        assert!(serde_json::from_str::<UserListResponse>(r#"[[]]"#).is_err());
        assert!(serde_json::from_str::<LoginResponse>(
            r#"["token",604800,{"user_id":"id","username":"alice","role":"admin","enabled":true}]"#
        )
        .is_err());
    }
}
