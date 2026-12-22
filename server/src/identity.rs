use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};

use crate::dto::accounts::{
    ChangePasswordRequest, LoginRequest, LoginResponse, ResetPasswordRequest, Role,
    UserCreateRequest, UserListResponse, UserUpdateRequest, User,
};
use crate::foundation::{self, Error, Store};
use crate::policy::Rejection;

/// Access-token lifetime in seconds.
pub const SESSION_TTL_SECONDS: u64 = 604800;
/// Bootstrap administrator username.
pub const BOOTSTRAP_USERNAME: &str = "admin";

const IDENTITY_SCHEMA: &str = "
CREATE TABLE users (
    user_id TEXT PRIMARY KEY NOT NULL CHECK (length(CAST(user_id AS BLOB)) > 0),
    username TEXT NOT NULL UNIQUE CHECK (length(CAST(username AS BLOB)) > 0),
    role TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    password_hash TEXT NOT NULL,
    is_bootstrap INTEGER NOT NULL DEFAULT 0 CHECK (is_bootstrap IN (0, 1))
);
CREATE TABLE sessions (
    token_digest TEXT PRIMARY KEY NOT NULL CHECK (length(token_digest) = 64),
    user_id TEXT NOT NULL CHECK (length(CAST(user_id AS BLOB)) > 0),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX sessions_user_id ON sessions(user_id);
CREATE TABLE retired_user_ids (
    user_id TEXT PRIMARY KEY NOT NULL CHECK (length(CAST(user_id AS BLOB)) > 0)
);
";

/// Caller identity for account administration.
///
/// `Local` is the trusted local database operator (CLI and in-memory test
/// setup) and never originates from an HTTP request. `Bearer` carries the
/// opaque session token supplied by an HTTP caller; authorization and role
/// checks always re-evaluate it inside the operation transaction.
#[derive(Copy, Clone)]
pub enum Actor<'a> {
    Local,
    Bearer(&'a str),
}

/// Create the identity-owned account tables inside the caller's bootstrap
/// transaction.
pub(crate) fn init(tx: &Transaction<'_>) -> Result<(), Error> {
    tx.execute_batch(IDENTITY_SCHEMA)?;
    Ok(())
}

/// Create the single first-startup bootstrap administrator inside the caller's
/// bootstrap transaction. The adjacent credential file is owned by `Store`.
pub(crate) fn bootstrap(tx: &Transaction<'_>, password: &str) -> Result<(), Error> {
    validate_password(password)?;
    let existing: i64 = tx.query_row(
        "SELECT COUNT(*) FROM users WHERE is_bootstrap = 1 OR username = ?1",
        params![BOOTSTRAP_USERNAME],
        |row| row.get(0),
    )?;
    if existing != 0 {
        return Err(Error::Storage);
    }
    let user_id = generate_user_id(tx)?;
    let password_hash = hash_password(password)?;
    tx.execute(
        "INSERT INTO users (user_id, username, role, enabled, password_hash, is_bootstrap) \
         VALUES (?1, ?2, 'admin', 1, ?3, 1)",
        params![user_id.as_str(), BOOTSTRAP_USERNAME, password_hash],
    )?;
    Ok(())
}

/// Generate an opaque server-assigned request identifier.
pub fn new_request_id() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Storage)?;
    Ok(hex_encode(&bytes))
}

/// Create an enabled local administrator on a schema-only store.
///
/// This is the trusted `Actor::Local` setup helper for in-memory stores and
/// tests; it never marks the account as the file-backed bootstrap identity.
pub fn create_local_admin(
    store: &mut Store,
    username: &str,
    password: &str,
) -> Result<User, Error> {
    let request_id = new_request_id()?;
    store.create_user(
        Actor::Local,
        UserCreateRequest {
            username: username.to_owned(),
            password: password.to_owned(),
            role: Role::Admin,
        },
        &request_id,
    )
}

impl Store {
    /// Authenticate a login request and create a new independent session.
    pub fn login(&mut self, request: LoginRequest) -> Result<LoginResponse, Error> {
        let request_id = new_request_id()?;
        self.login_audited(request, &request_id)
    }

    /// Login entry point used by the HTTP layer with its request identifier.
    pub fn login_audited(
        &mut self,
        request: LoginRequest,
        request_id: &str,
    ) -> Result<LoginResponse, Error> {
        validate_username(&request.username)?;
        validate_password(&request.password)?;
        let at = now_ms()?;
        let now = now_secs()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        let record: Option<(String, String, String, i64, String)> = tx
            .query_row(
                "SELECT user_id, username, role, enabled, password_hash \
                 FROM users WHERE username = ?1",
                params![request.username.as_str()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((user_id, username, role_text, enabled, password_hash)) = record else {
            // Perform the same Argon2 verification work as for an existing
            // account so unknown-account attempts do not have a shorter cost.
            let placeholder = placeholder_password_hash()?;
            let _ = verify_password(&request.password, placeholder)?;
            audit_login_failure(&tx, request_id, at)?;
            tx.commit()?;
            return Err(Error::Denied(Rejection::Unauthenticated));
        };
        let password_matches = verify_password(&request.password, &password_hash)?;
        if enabled != 1 || !password_matches {
            audit_login_failure(&tx, request_id, at)?;
            tx.commit()?;
            return Err(Error::Denied(Rejection::Unauthenticated));
        }
        let role = parse_role(&role_text)?;
        let token = generate_token()?;
        let digest = token_digest(&token);
        let expires_at = now
            .checked_add(i64::try_from(SESSION_TTL_SECONDS).map_err(|_| Error::Storage)?)
            .ok_or(Error::Storage)?;
        tx.execute(
            "INSERT INTO sessions (token_digest, user_id, created_at, expires_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![digest.as_str(), user_id.as_str(), now, expires_at],
        )?;
        let user = User {
            user_id,
            username,
            role,
            enabled: true,
        };
        foundation::audit(
            &tx,
            "login_succeeded",
            request_id,
            Some(user.user_id.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        Ok(LoginResponse {
            access_token: token,
            expires_in: SESSION_TTL_SECONDS,
            user,
        })
    }

    /// Return the account for a valid session token.
    pub fn current_user(&mut self, token: &str) -> Result<User, Error> {
        let request_id = new_request_id()?;
        self.current_user_audited(token, &request_id)
    }

    /// Session lookup used by the HTTP layer with its request identifier.
    pub fn current_user_audited(&mut self, token: &str, request_id: &str) -> Result<User, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        match authenticate(&tx, token) {
            Ok(user) => {
                tx.commit()?;
                Ok(user)
            }
            Err(Error::Denied(Rejection::Unauthenticated)) => {
                let at = now_ms()?;
                audit_auth_failure(&tx, token, request_id, None, at)?;
                tx.commit()?;
                Err(Error::Denied(Rejection::Unauthenticated))
            }
            Err(error) => Err(error),
        }
    }

    /// Authenticate a Bearer token before request-body parsing.
    pub fn authenticate_request(
        &mut self,
        token: &str,
        request_id: &str,
    ) -> Result<User, Error> {
        self.current_user_audited(token, request_id)
    }

    /// Atomically authenticate the session and require an enabled
    /// administrator role in one transaction, auditing failures.
    ///
    /// A revoked, expired, disabled, or deleted account yields `401`
    /// `unauthenticated`; only a valid non-admin session yields audited `403`
    /// `insufficient_role`.
    pub fn authorize_admin_request(
        &mut self,
        token: &str,
        request_id: &str,
    ) -> Result<User, Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let user = match authenticate(&tx, token) {
            Ok(user) => user,
            Err(Error::Denied(Rejection::Unauthenticated)) => {
                audit_auth_failure(&tx, token, request_id, None, at)?;
                tx.commit()?;
                return Err(Error::Denied(Rejection::Unauthenticated));
            }
            Err(error) => return Err(error),
        };
        if user.role != Role::Admin {
            foundation::audit(
                &tx,
                "authorization_denied",
                request_id,
                Some(user.user_id.as_str()),
                None,
                at,
            )?;
            tx.commit()?;
            return Err(Error::Denied(Rejection::InsufficientRole));
        }
        tx.commit()?;
        Ok(user)
    }

    /// Invalidate only the session identified by the presented token.
    pub fn logout(&mut self, token: &str) -> Result<(), Error> {
        let request_id = new_request_id()?;
        self.logout_audited(token, &request_id)
    }

    /// Logout entry point used by the HTTP layer with its request identifier.
    pub fn logout_audited(&mut self, token: &str, request_id: &str) -> Result<(), Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let user = match authenticate(&tx, token) {
            Ok(user) => user,
            Err(Error::Denied(Rejection::Unauthenticated)) => {
                audit_auth_failure(&tx, token, request_id, None, at)?;
                tx.commit()?;
                return Err(Error::Denied(Rejection::Unauthenticated));
            }
            Err(error) => return Err(error),
        };
        let digest = token_digest(token);
        tx.execute(
            "DELETE FROM sessions WHERE token_digest = ?1",
            params![digest.as_str()],
        )?;
        foundation::audit(
            &tx,
            "logout",
            request_id,
            Some(user.user_id.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Change the current account's password, invalidating every session of the
    /// account including the requesting session.
    pub fn change_password(
        &mut self,
        token: &str,
        request: ChangePasswordRequest,
    ) -> Result<(), Error> {
        let request_id = new_request_id()?;
        self.change_password_audited(token, request, &request_id)
    }

    /// Password-change entry point used by the HTTP layer.
    pub fn change_password_audited(
        &mut self,
        token: &str,
        request: ChangePasswordRequest,
        request_id: &str,
    ) -> Result<(), Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let user = match authenticate(&tx, token) {
            Ok(user) => user,
            Err(Error::Denied(Rejection::Unauthenticated)) => {
                audit_auth_failure(&tx, token, request_id, None, at)?;
                tx.commit()?;
                return Err(Error::Denied(Rejection::Unauthenticated));
            }
            Err(error) => return Err(error),
        };
        let stored_hash: Option<String> = tx
            .query_row(
                "SELECT password_hash FROM users WHERE user_id = ?1",
                params![user.user_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(stored_hash) = stored_hash else {
            foundation::audit(
                &tx,
                "auth_invalid",
                request_id,
                Some(user.user_id.as_str()),
                None,
                at,
            )?;
            tx.commit()?;
            return Err(Error::Denied(Rejection::Unauthenticated));
        };
        if !verify_password(&request.current_password, &stored_hash)? {
            foundation::audit(
                &tx,
                "auth_invalid",
                request_id,
                Some(user.user_id.as_str()),
                None,
                at,
            )?;
            tx.commit()?;
            return Err(Error::Denied(Rejection::Unauthenticated));
        }
        validate_password(&request.new_password)?;
        let new_hash = hash_password(&request.new_password)?;
        let was_bootstrap = is_bootstrap(&tx, &user.user_id)?;
        if was_bootstrap {
            foundation::mark_bootstrap_cleanup(&tx)?;
        }
        tx.execute(
            "UPDATE users SET password_hash = ?1, is_bootstrap = 0 WHERE user_id = ?2",
            params![new_hash, user.user_id.as_str()],
        )?;
        tx.execute(
            "DELETE FROM sessions WHERE user_id = ?1",
            params![user.user_id.as_str()],
        )?;
        foundation::audit(
            &tx,
            "password_changed",
            request_id,
            Some(user.user_id.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        if was_bootstrap {
            self.cleanup_bootstrap_file_best_effort();
        }
        Ok(())
    }

    /// Create an enabled account with the supplied role.
    pub fn create_user(
        &mut self,
        actor: Actor<'_>,
        request: UserCreateRequest,
        request_id: &str,
    ) -> Result<User, Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor_user = match authorize_actor(&tx, actor, request_id, at) {
            Ok(user) => user,
            Err((error, audited)) => {
                if audited {
                    tx.commit()?;
                }
                return Err(error);
            }
        };
        validate_username(&request.username)?;
        validate_password(&request.password)?;
        let taken: i64 = tx.query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1",
            params![request.username.as_str()],
            |row| row.get(0),
        )?;
        if taken != 0 {
            return Err(Error::Denied(Rejection::UsernameTaken));
        }
        let user_id = generate_user_id(&tx)?;
        let password_hash = hash_password(&request.password)?;
        tx.execute(
            "INSERT INTO users (user_id, username, role, enabled, password_hash, is_bootstrap) \
             VALUES (?1, ?2, ?3, 1, ?4, 0)",
            params![
                user_id.as_str(),
                request.username.as_str(),
                role_to_db(request.role),
                password_hash
            ],
        )?;
        let user = User {
            user_id,
            username: request.username,
            role: request.role,
            enabled: true,
        };
        foundation::audit(
            &tx,
            "user_created",
            request_id,
            actor_user.as_ref().map(|user| user.user_id.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        Ok(user)
    }

    /// List all accounts in stable ascending username order.
    pub fn list_users(
        &mut self,
        actor: Actor<'_>,
        request_id: &str,
    ) -> Result<UserListResponse, Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Err((error, audited)) = authorize_actor(&tx, actor, request_id, at) {
            if audited {
                tx.commit()?;
            }
            return Err(error);
        }
        let mut users = load_all_users(&tx)?;
        users.sort_by(|left, right| left.username.cmp(&right.username));
        tx.commit()?;
        Ok(UserListResponse { users })
    }

    /// Return one live account by permanent user identifier.
    pub fn get_user(
        &mut self,
        actor: Actor<'_>,
        user_id: &str,
        request_id: &str,
    ) -> Result<User, Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Err((error, audited)) = authorize_actor(&tx, actor, request_id, at) {
            if audited {
                tx.commit()?;
            }
            return Err(error);
        }
        let user = load_user_by_id(&tx, user_id)?
            .ok_or(Error::Denied(Rejection::NotFound))?;
        tx.commit()?;
        Ok(user)
    }

    /// Apply optional role and enabled changes, protecting the last enabled
    /// administrator and invalidating sessions on role change or disable.
    pub fn update_user(
        &mut self,
        actor: Actor<'_>,
        user_id: &str,
        request: UserUpdateRequest,
        request_id: &str,
    ) -> Result<User, Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor_user = match authorize_actor(&tx, actor, request_id, at) {
            Ok(user) => user,
            Err((error, audited)) => {
                if audited {
                    tx.commit()?;
                }
                return Err(error);
            }
        };
        let target = load_user_by_id(&tx, user_id)?
            .ok_or(Error::Denied(Rejection::NotFound))?;
        if request.role.is_none() && request.enabled.is_none() {
            return Err(Error::InvalidInput);
        }
        let new_role = request.role.unwrap_or(target.role);
        let new_enabled = request.enabled.unwrap_or(target.enabled);
        let role_changed = new_role != target.role;
        let disabled_now = target.enabled && !new_enabled;
        if target.enabled
            && target.role == Role::Admin
            && !(new_role == Role::Admin && new_enabled)
            && !has_other_enabled_admin(&tx, &target.user_id)?
        {
            return Err(Error::Denied(Rejection::LastAdmin));
        }
        tx.execute(
            "UPDATE users SET role = ?1, enabled = ?2 WHERE user_id = ?3",
            params![
                role_to_db(new_role),
                if new_enabled { 1 } else { 0 },
                target.user_id.as_str()
            ],
        )?;
        if role_changed || disabled_now {
            tx.execute(
                "DELETE FROM sessions WHERE user_id = ?1",
                params![target.user_id.as_str()],
            )?;
        }
        foundation::audit(
            &tx,
            "user_updated",
            request_id,
            actor_user.as_ref().map(|user| user.user_id.as_str()),
            None,
            at,
        )?;
        let updated = User {
            user_id: target.user_id,
            username: target.username,
            role: new_role,
            enabled: new_enabled,
        };
        tx.commit()?;
        Ok(updated)
    }

    /// Physically delete an account, retire its identifier permanently, and
    /// invalidate all of its sessions.
    pub fn delete_user(
        &mut self,
        actor: Actor<'_>,
        user_id: &str,
        request_id: &str,
    ) -> Result<(), Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor_user = match authorize_actor(&tx, actor, request_id, at) {
            Ok(user) => user,
            Err((error, audited)) => {
                if audited {
                    tx.commit()?;
                }
                return Err(error);
            }
        };
        let target = load_user_by_id(&tx, user_id)?
            .ok_or(Error::Denied(Rejection::NotFound))?;
        if target.enabled
            && target.role == Role::Admin
            && !has_other_enabled_admin(&tx, &target.user_id)?
        {
            return Err(Error::Denied(Rejection::LastAdmin));
        }
        let was_bootstrap = is_bootstrap(&tx, &target.user_id)?;
        if was_bootstrap {
            foundation::mark_bootstrap_cleanup(&tx)?;
        }
        tx.execute(
            "DELETE FROM sessions WHERE user_id = ?1",
            params![target.user_id.as_str()],
        )?;
        tx.execute(
            "DELETE FROM users WHERE user_id = ?1",
            params![target.user_id.as_str()],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO retired_user_ids (user_id) VALUES (?1)",
            params![target.user_id.as_str()],
        )?;
        foundation::audit(
            &tx,
            "user_deleted",
            request_id,
            actor_user.as_ref().map(|user| user.user_id.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        if was_bootstrap {
            self.cleanup_bootstrap_file_best_effort();
        }
        Ok(())
    }

    /// Reset a target account's password and invalidate all its sessions.
    pub fn reset_password(
        &mut self,
        actor: Actor<'_>,
        user_id: &str,
        request: ResetPasswordRequest,
        request_id: &str,
    ) -> Result<(), Error> {
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let actor_user = match authorize_actor(&tx, actor, request_id, at) {
            Ok(user) => user,
            Err((error, audited)) => {
                if audited {
                    tx.commit()?;
                }
                return Err(error);
            }
        };
        let target = load_user_by_id(&tx, user_id)?
            .ok_or(Error::Denied(Rejection::NotFound))?;
        validate_password(&request.new_password)?;
        let new_hash = hash_password(&request.new_password)?;
        let was_bootstrap = is_bootstrap(&tx, &target.user_id)?;
        if was_bootstrap {
            foundation::mark_bootstrap_cleanup(&tx)?;
        }
        tx.execute(
            "UPDATE users SET password_hash = ?1, is_bootstrap = 0 WHERE user_id = ?2",
            params![new_hash, target.user_id.as_str()],
        )?;
        tx.execute(
            "DELETE FROM sessions WHERE user_id = ?1",
            params![target.user_id.as_str()],
        )?;
        foundation::audit(
            &tx,
            "password_reset",
            request_id,
            actor_user.as_ref().map(|user| user.user_id.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        if was_bootstrap {
            self.cleanup_bootstrap_file_best_effort();
        }
        Ok(())
    }
}

/// Validate a Bearer session inside a caller-owned transaction without
/// auditing; callers audit denials atomically in the same transaction.
pub(crate) fn authenticate(tx: &Transaction<'_>, token: &str) -> Result<User, Error> {
    if !is_valid_token(token) {
        return Err(Error::Denied(Rejection::Unauthenticated));
    }
    let digest = token_digest(token);
    let now = now_secs()?;
    let record: Option<(String, String, String, i64, i64)> = tx
        .query_row(
            "SELECT u.user_id, u.username, u.role, u.enabled, s.expires_at \
             FROM sessions s JOIN users u ON u.user_id = s.user_id \
             WHERE s.token_digest = ?1",
            params![digest.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((user_id, username, role_text, enabled, expires_at)) = record else {
        return Err(Error::Denied(Rejection::Unauthenticated));
    };
    if expires_at <= now || enabled != 1 {
        return Err(Error::Denied(Rejection::Unauthenticated));
    }
    Ok(User {
        user_id,
        username,
        role: parse_role(&role_text)?,
        enabled: true,
    })
}

/// Append an authentication-failure audit row with a content-free event and a
/// null or resolved principal identifier.
pub(crate) fn audit_auth_failure(
    tx: &Transaction<'_>,
    token: &str,
    request_id: &str,
    run_id: Option<&str>,
    at: i64,
) -> Result<(), Error> {
    let (event, principal) = auth_failure_details(tx, token)?;
    foundation::audit(tx, event, request_id, principal.as_deref(), run_id, at)?;
    Ok(())
}

fn auth_failure_details(
    tx: &Transaction<'_>,
    token: &str,
) -> Result<(&'static str, Option<String>), Error> {
    if token.is_empty() {
        return Ok(("auth_missing", None));
    }
    if !is_valid_token(token) {
        return Ok(("auth_invalid", None));
    }
    let digest = token_digest(token);
    let now = now_secs()?;
    let record: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT u.user_id, u.enabled, s.expires_at \
             FROM sessions s JOIN users u ON u.user_id = s.user_id \
             WHERE s.token_digest = ?1",
            params![digest.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    match record {
        None => Ok(("auth_invalid", None)),
        Some((user_id, enabled, expires_at)) => {
            if expires_at <= now {
                Ok(("auth_expired", Some(user_id)))
            } else if enabled != 1 {
                Ok(("auth_invalid", Some(user_id)))
            } else {
                Ok(("auth_invalid", Some(user_id)))
            }
        }
    }
}

fn authorize_actor(
    tx: &Transaction<'_>,
    actor: Actor<'_>,
    request_id: &str,
    at: i64,
) -> Result<Option<User>, (Error, bool)> {
    match actor {
        Actor::Local => Ok(None),
        Actor::Bearer(token) => match authenticate(tx, token) {
            Ok(user) => {
                if user.role == Role::Admin {
                    Ok(Some(user))
                } else {
                    foundation::audit(
                        tx,
                        "authorization_denied",
                        request_id,
                        Some(user.user_id.as_str()),
                        None,
                        at,
                    )
                    .map_err(|error| (error, false))?;
                    Err((Error::Denied(Rejection::InsufficientRole), true))
                }
            }
            Err(Error::Denied(Rejection::Unauthenticated)) => {
                audit_auth_failure(tx, token, request_id, None, at)
                    .map_err(|error| (error, false))?;
                Err((Error::Denied(Rejection::Unauthenticated), true))
            }
            Err(error) => Err((error, false)),
        },
    }
}

fn audit_login_failure(tx: &Transaction<'_>, request_id: &str, at: i64) -> Result<(), Error> {
    foundation::audit(tx, "login_failed", request_id, None, None, at)?;
    Ok(())
}

fn load_user_by_id(tx: &Transaction<'_>, user_id: &str) -> Result<Option<User>, Error> {
    let row: Option<(String, String, String, i64)> = tx
        .query_row(
            "SELECT user_id, username, role, enabled FROM users WHERE user_id = ?1",
            params![user_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((user_id, username, role_text, enabled)) => Ok(Some(User {
            user_id,
            username,
            role: parse_role(&role_text)?,
            enabled: enabled == 1,
        })),
    }
}

fn load_all_users(tx: &Transaction<'_>) -> Result<Vec<User>, Error> {
    let mut statement = tx.prepare("SELECT user_id, username, role, enabled FROM users")?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut users = Vec::new();
    for row in rows {
        let (user_id, username, role_text, enabled) = row?;
        users.push(User {
            user_id,
            username,
            role: parse_role(&role_text)?,
            enabled: enabled == 1,
        });
    }
    Ok(users)
}

fn has_other_enabled_admin(tx: &Transaction<'_>, user_id: &str) -> Result<bool, Error> {
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM users WHERE role = 'admin' AND enabled = 1 AND user_id <> ?1",
        params![user_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn is_bootstrap(tx: &Transaction<'_>, user_id: &str) -> Result<bool, Error> {
    let flag: Option<i64> = tx
        .query_row(
            "SELECT is_bootstrap FROM users WHERE user_id = ?1",
            params![user_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(flag == Some(1))
}

fn generate_user_id(tx: &Transaction<'_>) -> Result<String, Error> {
    for _ in 0..8 {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| Error::Storage)?;
        let candidate = hex_encode(&bytes);
        let active: i64 = tx.query_row(
            "SELECT COUNT(*) FROM users WHERE user_id = ?1",
            params![candidate.as_str()],
            |row| row.get(0),
        )?;
        if active != 0 {
            continue;
        }
        let retired: i64 = tx.query_row(
            "SELECT COUNT(*) FROM retired_user_ids WHERE user_id = ?1",
            params![candidate.as_str()],
            |row| row.get(0),
        )?;
        if retired != 0 {
            continue;
        }
        return Ok(candidate);
    }
    Err(Error::Storage)
}

fn generate_token() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::Storage)?;
    Ok(hex_encode(&bytes))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

/// SHA-256 over the exact 64-character ASCII token string, never over decoded
/// bytes.
fn token_digest(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    hex_encode(digest.as_slice())
}

fn is_valid_token(token: &str) -> bool {
    token.len() == 64
        && token
            .as_bytes()
            .iter()
            .all(|byte| matches!(*byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn parse_role(text: &str) -> Result<Role, Error> {
    match text {
        "admin" => Ok(Role::Admin),
        "member" => Ok(Role::Member),
        _ => Err(Error::Storage),
    }
}

fn role_to_db(role: Role) -> &'static str {
    match role {
        Role::Admin => "admin",
        Role::Member => "member",
    }
}

/// Validate the exact username domain without touching storage.
pub fn validate_username(username: &str) -> Result<(), Error> {
    let mut count = 0usize;
    for character in username.chars() {
        if character.is_whitespace() || character.is_control() {
            return Err(Error::InvalidInput);
        }
        count += 1;
        if count > 64 {
            return Err(Error::InvalidInput);
        }
    }
    if count == 0 {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

/// Validate the exact password domain without touching storage.
pub fn validate_password(password: &str) -> Result<(), Error> {
    let mut count = 0usize;
    for _ in password.chars() {
        count += 1;
        if count > 128 {
            return Err(Error::InvalidInput);
        }
    }
    if count < 8 {
        return Err(Error::InvalidInput);
    }
    Ok(())
}

static PLACEHOLDER_PASSWORD_HASH: LazyLock<Result<String, ()>> = LazyLock::new(|| {
    let mut salt_bytes = [0u8; 16];
    getrandom::fill(&mut salt_bytes).map_err(|_| ())?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|_| ())?;
    Argon2::default()
        .hash_password(b"uniform-cost-placeholder", &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| ())
});

fn placeholder_password_hash() -> Result<&'static str, Error> {
    match &*PLACEHOLDER_PASSWORD_HASH {
        Ok(hash) => Ok(hash.as_str()),
        Err(()) => Err(Error::Storage),
    }
}

fn hash_password(password: &str) -> Result<String, Error> {
    let mut salt_bytes = [0u8; 16];
    getrandom::fill(&mut salt_bytes).map_err(|_| Error::Storage)?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|_| Error::Storage)?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| Error::Storage)?;
    Ok(hash.to_string())
}

fn verify_password(password: &str, encoded: &str) -> Result<bool, Error> {
    let parsed = PasswordHash::new(encoded).map_err(|_| Error::Storage)?;
    match Argon2::default().verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(argon2::password_hash::Error::Password) => Ok(false),
        Err(_) => Err(Error::Storage),
    }
}

fn now_secs() -> Result<i64, Error> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Storage)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| Error::Storage)
}

fn now_ms() -> Result<i64, Error> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Storage)?
        .as_millis();
    i64::try_from(millis).map_err(|_| Error::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::accounts::{
        ChangePasswordRequest, LoginRequest, LoginResponse, ResetPasswordRequest, Role, User,
        UserCreateRequest, UserUpdateRequest,
    };
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "homework-server-identity-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn db(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn memory() -> Store {
        Store::create(Path::new(":memory:")).unwrap()
    }

    fn create_user(store: &mut Store, username: &str, password: &str, role: Role) -> User {
        store
            .create_user(
                Actor::Local,
                UserCreateRequest {
                    username: username.to_owned(),
                    password: password.to_owned(),
                    role,
                },
                "test-create",
            )
            .unwrap()
    }

    fn login(store: &mut Store, username: &str, password: &str) -> Result<LoginResponse, Error> {
        store.login(LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
        })
    }

    fn audit_rows(store: &Store) -> Vec<(String, String, Option<String>)> {
        let mut statement = store
            .conn
            .prepare("SELECT event, request_id, principal_id FROM audit ORDER BY id")
            .unwrap();
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    #[test]
    fn exact_domains_case_sensitive_uniqueness_and_password_hashing() {
        let mut store = memory();
        assert_eq!(
            create_local_admin(&mut store, " admin", "password-1"),
            Err(Error::InvalidInput)
        );
        assert_eq!(
            create_local_admin(&mut store, &"u".repeat(65), "password-1"),
            Err(Error::InvalidInput)
        );
        assert_eq!(
            create_local_admin(&mut store, "admin", "short"),
            Err(Error::InvalidInput)
        );
        assert_eq!(
            create_local_admin(&mut store, "admin", &"p".repeat(129)),
            Err(Error::InvalidInput)
        );

        let unicode_username = "é".repeat(64);
        let mut long_password = "p".repeat(127);
        long_password.push('é');
        assert_eq!(long_password.chars().count(), 128);
        let unicode_admin =
            create_local_admin(&mut store, &unicode_username, &long_password).unwrap();
        assert_eq!(unicode_admin.username, unicode_username);
        assert_eq!(unicode_admin.role, Role::Admin);
        assert!(unicode_admin.enabled);
        assert!(login(&mut store, &unicode_username, &long_password).is_ok());

        assert_eq!(
            create_local_admin(&mut store, &unicode_username, "password-1"),
            Err(Error::Denied(Rejection::UsernameTaken))
        );
        let alice = create_user(&mut store, "Alice", "alice-pass-1", Role::Member);
        let alice_lower = create_user(&mut store, "alice", "alice-pass-2", Role::Member);
        assert_ne!(alice.user_id, alice_lower.user_id);
        assert!(login(&mut store, "Alice", "alice-pass-1").is_ok());
        assert!(login(&mut store, "alice", "alice-pass-2").is_ok());
        assert_eq!(
            login(&mut store, "ALICE", "alice-pass-1"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            login(&mut store, "Alice", "alice-pass-2"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );

        let stored_hash: String = store
            .conn
            .query_row(
                "SELECT password_hash FROM users WHERE user_id = ?1",
                params![alice.user_id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert!(stored_hash.starts_with("$argon2id$"));
        assert!(!stored_hash.contains("alice-pass-1"));
    }

    #[test]
    fn sessions_store_digest_only_logout_current_only_and_expiry() {
        let mut store = memory();
        let admin = create_local_admin(&mut store, "admin", "admin-pass-1").unwrap();
        let first = login(&mut store, "admin", "admin-pass-1").unwrap();
        let second = login(&mut store, "admin", "admin-pass-1").unwrap();
        assert_eq!(first.expires_in, SESSION_TTL_SECONDS);
        assert_eq!(second.expires_in, SESSION_TTL_SECONDS);
        assert_ne!(first.access_token, second.access_token);
        assert!(is_valid_token(&first.access_token));
        assert!(is_valid_token(&second.access_token));
        assert_eq!(first.user.user_id, admin.user_id);

        let stored: Vec<(String, String, i64, i64)> = store
            .conn
            .prepare("SELECT token_digest, user_id, created_at, expires_at FROM sessions ORDER BY token_digest")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(stored.len(), 2);
        let first_digest = token_digest(&first.access_token);
        let second_digest = token_digest(&second.access_token);
        assert_ne!(first_digest, second_digest);
        for (digest, user_id, created_at, expires_at) in &stored {
            assert!(
                digest == &first_digest || digest == &second_digest,
                "digest must match a presented token"
            );
            assert_eq!(digest.len(), 64);
            assert_ne!(digest, &first.access_token);
            assert_ne!(digest, &second.access_token);
            assert_eq!(user_id, &admin.user_id);
            assert_eq!(
                *expires_at - *created_at,
                i64::try_from(SESSION_TTL_SECONDS).unwrap()
            );
        }
        let db_bytes = {
            let mut statement = store
                .conn
                .prepare("SELECT token_digest FROM sessions")
                .unwrap();
            let digests: Vec<String> = statement
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            digests.join(",")
        };
        assert!(!db_bytes.contains(first.access_token.as_str()));
        assert!(!db_bytes.contains(second.access_token.as_str()));

        assert_eq!(
            store.current_user(&first.access_token).unwrap().user_id,
            admin.user_id
        );
        store.logout(&first.access_token).unwrap();
        assert_eq!(
            store.current_user(&first.access_token),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.current_user(&second.access_token).unwrap().username,
            "admin"
        );
        assert_eq!(
            store.logout(&first.access_token),
            Err(Error::Denied(Rejection::Unauthenticated))
        );

        let uppercase = "A".repeat(64);
        let non_hex = "g".repeat(64);
        let short_token = &first.access_token[..63];
        for malformed in [
            "",
            "abc",
            uppercase.as_str(),
            non_hex.as_str(),
            short_token,
        ] {
            assert_eq!(
                store.current_user(malformed),
                Err(Error::Denied(Rejection::Unauthenticated))
            );
        }

        let digest = token_digest(&second.access_token);
        let expired_at = now_secs().unwrap() - 1;
        store
            .conn
            .execute(
                "UPDATE sessions SET expires_at = ?1 WHERE token_digest = ?2",
                params![expired_at, digest],
            )
            .unwrap();
        assert_eq!(
            store.current_user(&second.access_token),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let fresh = login(&mut store, "admin", "admin-pass-1").unwrap();
        assert_eq!(
            store.current_user(&fresh.access_token).unwrap().user_id,
            admin.user_id
        );
    }

    #[test]
    fn authentication_and_role_denials_audit_correlated_request_ids() {
        let mut store = memory();
        let admin = create_local_admin(&mut store, "admin", "admin-pass-1").unwrap();
        let admin_login = login(&mut store, "admin", "admin-pass-1").unwrap();
        assert_eq!(admin_login.user.user_id, admin.user_id);
        let member = create_user(&mut store, "member", "member-pass-1", Role::Member);
        let member_login = login(&mut store, "member", "member-pass-1").unwrap();

        assert_eq!(
            store.current_user_audited("not-a-token", "req-malformed"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.login_audited(
                LoginRequest {
                    username: "admin".to_owned(),
                    password: "wrong-password".to_owned(),
                },
                "req-login-failed",
            ),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.list_users(Actor::Bearer(&member_login.access_token), "req-member-list"),
            Err(Error::Denied(Rejection::InsufficientRole))
        );
        assert_eq!(
            store.create_user(
                Actor::Bearer(&member_login.access_token),
                UserCreateRequest {
                    username: "intruder".to_owned(),
                    password: "intruder-pass-1".to_owned(),
                    role: Role::Member,
                },
                "req-member-create",
            ),
            Err(Error::Denied(Rejection::InsufficientRole))
        );
        assert_eq!(
            store.get_user(Actor::Local, &member.user_id, "req-get").unwrap().username,
            "member"
        );

        let rows = audit_rows(&store);
        assert!(rows.iter().any(|(event, request_id, principal)| {
            event == "auth_invalid"
                && request_id == "req-malformed"
                && principal.is_none()
        }));
        assert!(rows.iter().any(|(event, request_id, principal)| {
            event == "login_failed"
                && request_id == "req-login-failed"
                && principal.is_none()
        }));
        assert!(rows.iter().any(|(event, request_id, principal)| {
            event == "authorization_denied"
                && request_id == "req-member-list"
                && principal.as_deref() == Some(member.user_id.as_str())
        }));
        assert!(rows.iter().any(|(event, request_id, principal)| {
            event == "authorization_denied"
                && request_id == "req-member-create"
                && principal.as_deref() == Some(member.user_id.as_str())
        }));
        assert!(rows.iter().any(|(event, request_id, principal)| {
            event == "login_succeeded"
                && request_id.is_empty() == false
                && principal.as_deref() == Some(admin.user_id.as_str())
        }));
        let all_text = rows
            .iter()
            .map(|(event, request_id, principal)| {
                format!(
                    "{event} {request_id} {}",
                    principal.as_deref().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!all_text.contains("wrong-password"));
        assert!(!all_text.contains(member_login.access_token.as_str()));
        assert!(!all_text.contains("intruder-pass-1"));
    }

    #[test]
    fn change_reset_disable_role_and_delete_invalidate_sessions_and_retire_ids() {
        let mut store = memory();
        let admin = create_local_admin(&mut store, "admin", "admin-pass-1").unwrap();
        let dave = create_user(&mut store, "dave", "dave-pass-1", Role::Member);
        let first = login(&mut store, "dave", "dave-pass-1").unwrap().access_token;
        let second = login(&mut store, "dave", "dave-pass-1").unwrap().access_token;

        assert_eq!(
            store.change_password(
                &first,
                ChangePasswordRequest {
                    current_password: "wrong-current".to_owned(),
                    new_password: "dave-pass-2".to_owned(),
                },
            ),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert!(store.current_user(&first).is_ok());
        assert_eq!(
            store.change_password(
                &first,
                ChangePasswordRequest {
                    current_password: "dave-pass-1".to_owned(),
                    new_password: "short".to_owned(),
                },
            ),
            Err(Error::InvalidInput)
        );
        assert!(store.current_user(&first).is_ok());

        store
            .change_password(
                &first,
                ChangePasswordRequest {
                    current_password: "dave-pass-1".to_owned(),
                    new_password: "dave-pass-2".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(
            store.current_user(&first),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.current_user(&second),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert!(login(&mut store, "dave", "dave-pass-1").is_err());
        let third = login(&mut store, "dave", "dave-pass-2").unwrap().access_token;

        let disabled = store
            .update_user(
                Actor::Local,
                &dave.user_id,
                UserUpdateRequest {
                    role: None,
                    enabled: Some(false),
                },
                "req-disable",
            )
            .unwrap();
        assert!(!disabled.enabled);
        assert_eq!(
            store.current_user(&third),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert!(login(&mut store, "dave", "dave-pass-2").is_err());
        store
            .update_user(
                Actor::Local,
                &dave.user_id,
                UserUpdateRequest {
                    role: None,
                    enabled: Some(true),
                },
                "req-enable",
            )
            .unwrap();
        assert_eq!(
            store.current_user(&third),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let fourth = login(&mut store, "dave", "dave-pass-2").unwrap().access_token;

        store
            .update_user(
                Actor::Local,
                &dave.user_id,
                UserUpdateRequest {
                    role: Some(Role::Admin),
                    enabled: None,
                },
                "req-promote",
            )
            .unwrap();
        assert_eq!(
            store.current_user(&fourth),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let fifth = login(&mut store, "dave", "dave-pass-2").unwrap().access_token;

        store
            .update_user(
                Actor::Local,
                &dave.user_id,
                UserUpdateRequest {
                    role: Some(Role::Member),
                    enabled: None,
                },
                "req-demote",
            )
            .unwrap();
        assert_eq!(
            store.current_user(&fifth),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        let sixth = login(&mut store, "dave", "dave-pass-2").unwrap().access_token;

        store
            .reset_password(
                Actor::Local,
                &dave.user_id,
                ResetPasswordRequest {
                    new_password: "dave-pass-3".to_owned(),
                },
                "req-reset",
            )
            .unwrap();
        assert_eq!(
            store.current_user(&sixth),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert!(login(&mut store, "dave", "dave-pass-2").is_err());
        let seventh = login(&mut store, "dave", "dave-pass-3").unwrap().access_token;

        store
            .delete_user(Actor::Local, &dave.user_id, "req-delete")
            .unwrap();
        assert_eq!(
            store.current_user(&seventh),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.get_user(Actor::Local, &dave.user_id, "req-get-deleted"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert!(login(&mut store, "dave", "dave-pass-3").is_err());

        let reused = create_user(&mut store, "dave", "dave-pass-4", Role::Member);
        assert_ne!(reused.user_id, dave.user_id);
        assert_eq!(
            store.get_user(Actor::Local, &dave.user_id, "req-get-old"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert_eq!(
            store
                .get_user(Actor::Local, &reused.user_id, "req-get-new")
                .unwrap()
                .username,
            "dave"
        );
        let reused_token = login(&mut store, "dave", "dave-pass-4").unwrap().access_token;
        assert_eq!(
            store.current_user(&reused_token).unwrap().user_id,
            reused.user_id
        );
        assert_eq!(
            store
                .get_user(Actor::Local, &admin.user_id, "req-get-admin")
                .unwrap()
                .role,
            Role::Admin
        );
        assert_eq!(
            store.update_user(
                Actor::Local,
                &dave.user_id,
                UserUpdateRequest {
                    role: Some(Role::Admin),
                    enabled: None,
                },
                "req-stale-target",
            ),
            Err(Error::Denied(Rejection::NotFound))
        );
    }

    #[test]
    fn last_enabled_admin_protection_holds_on_update_and_delete() {
        let mut store = memory();
        let first = create_local_admin(&mut store, "first", "first-pass-1").unwrap();
        let token = login(&mut store, "first", "first-pass-1").unwrap().access_token;

        for request in [
            UserUpdateRequest {
                role: Some(Role::Member),
                enabled: None,
            },
            UserUpdateRequest {
                role: None,
                enabled: Some(false),
            },
        ] {
            assert_eq!(
                store.update_user(Actor::Local, &first.user_id, request, "req-last"),
                Err(Error::Denied(Rejection::LastAdmin))
            );
        }
        assert_eq!(
            store.delete_user(Actor::Local, &first.user_id, "req-del-last"),
            Err(Error::Denied(Rejection::LastAdmin))
        );
        assert_eq!(
            store.current_user(&token).unwrap().username,
            "first"
        );
        let unchanged = store
            .get_user(Actor::Local, &first.user_id, "req-get")
            .unwrap();
        assert_eq!(unchanged.role, Role::Admin);
        assert!(unchanged.enabled);

        let same_role = store
            .update_user(
                Actor::Local,
                &first.user_id,
                UserUpdateRequest {
                    role: Some(Role::Admin),
                    enabled: None,
                },
                "req-same-role",
            )
            .unwrap();
        assert_eq!(same_role.role, Role::Admin);
        assert!(store.current_user(&token).is_ok());
        let same_enabled = store
            .update_user(
                Actor::Local,
                &first.user_id,
                UserUpdateRequest {
                    role: None,
                    enabled: Some(true),
                },
                "req-same-enabled",
            )
            .unwrap();
        assert!(same_enabled.enabled);
        assert!(store.current_user(&token).is_ok());

        let second = create_user(&mut store, "second", "second-pass-1", Role::Admin);
        store
            .update_user(
                Actor::Local,
                &second.user_id,
                UserUpdateRequest {
                    role: None,
                    enabled: Some(false),
                },
                "req-disable-second",
            )
            .unwrap();
        assert_eq!(
            store.update_user(
                Actor::Local,
                &first.user_id,
                UserUpdateRequest {
                    role: Some(Role::Member),
                    enabled: None,
                },
                "req-demote-first-blocked",
            ),
            Err(Error::Denied(Rejection::LastAdmin))
        );
        assert_eq!(
            store.delete_user(Actor::Local, &first.user_id, "req-delete-first-blocked"),
            Err(Error::Denied(Rejection::LastAdmin))
        );
        store
            .update_user(
                Actor::Local,
                &second.user_id,
                UserUpdateRequest {
                    role: None,
                    enabled: Some(true),
                },
                "req-enable-second",
            )
            .unwrap();
        store
            .update_user(
                Actor::Local,
                &first.user_id,
                UserUpdateRequest {
                    role: Some(Role::Member),
                    enabled: None,
                },
                "req-demote-first",
            )
            .unwrap();
        assert_eq!(
            store.current_user(&token),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.delete_user(Actor::Local, &second.user_id, "req-delete-second-blocked"),
            Err(Error::Denied(Rejection::LastAdmin))
        );
        assert_eq!(
            store.delete_user(Actor::Local, &first.user_id, "req-delete-first-member"),
            Ok(())
        );
        assert_eq!(
            store.delete_user(Actor::Local, &second.user_id, "req-delete-second-last"),
            Err(Error::Denied(Rejection::LastAdmin))
        );
    }

    #[test]
    fn stale_preflight_cannot_bypass_invalidated_privileges() {
        let mut store = memory();
        let first = create_local_admin(&mut store, "first", "first-pass-1").unwrap();
        let first_token = login(&mut store, "first", "first-pass-1").unwrap().access_token;
        let second = create_user(&mut store, "second", "second-pass-1", Role::Admin);
        let second_token = login(&mut store, "second", "second-pass-1").unwrap().access_token;

        assert_eq!(
            store
                .authorize_admin_request(&second_token, "req-atomic-admin")
                .unwrap()
                .user_id,
            second.user_id
        );
        store
            .update_user(
                Actor::Bearer(&first_token),
                &second.user_id,
                UserUpdateRequest {
                    role: Some(Role::Member),
                    enabled: None,
                },
                "req-demote-second",
            )
            .unwrap();
        // A revoked/demoted session is reported as 401 in one atomic check,
        // never misreported as a 403 authorization failure.
        assert_eq!(
            store.authorize_admin_request(&second_token, "req-atomic-revoked"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.authenticate_request(&second_token, "req-preflight-revoked"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.create_user(
                Actor::Bearer(&second_token),
                UserCreateRequest {
                    username: "intruder".to_owned(),
                    password: "intruder-pass-1".to_owned(),
                    role: Role::Member,
                },
                "req-stale-create",
            ),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.get_user(Actor::Local, &second.user_id, "req-get"),
            Ok(User {
                user_id: second.user_id.clone(),
                username: "second".to_owned(),
                role: Role::Member,
                enabled: true,
            })
        );
        let member_token = login(&mut store, "second", "second-pass-1").unwrap().access_token;
        assert_eq!(
            store.authorize_admin_request(&member_token, "req-atomic-member"),
            Err(Error::Denied(Rejection::InsufficientRole))
        );
        assert_eq!(
            store.list_users(Actor::Bearer(&member_token), "req-member-list"),
            Err(Error::Denied(Rejection::InsufficientRole))
        );
        // Disabling the stale admin also makes the atomic re-check fail as
        // unauthenticated rather than authorizing a disabled account.
        let third = create_user(&mut store, "third", "third-pass-1", Role::Admin);
        let third_token = login(&mut store, "third", "third-pass-1").unwrap().access_token;
        assert!(store
            .authorize_admin_request(&third_token, "req-atomic-third")
            .is_ok());
        store
            .update_user(
                Actor::Local,
                &third.user_id,
                UserUpdateRequest {
                    role: None,
                    enabled: Some(false),
                },
                "req-disable-third",
            )
            .unwrap();
        assert_eq!(
            store.authorize_admin_request(&third_token, "req-recheck-disabled"),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store
                .get_user(Actor::Local, &third.user_id, "req-get-disabled")
                .unwrap()
                .enabled,
            false
        );
        assert_eq!(
            store.get_user(Actor::Local, &first.user_id, "req-get-first").unwrap().role,
            Role::Admin
        );
    }

    #[test]
    fn file_backed_auth_persistence_and_bootstrap_file_removal() {
        let directory = TempDir::new();
        let db = directory.db("accounts.sqlite3");
        let bootstrap = PathBuf::from(format!("{}.bootstrap", db.to_string_lossy()));

        {
            let _store = Store::create(&db).unwrap();
            assert!(bootstrap.is_file());
        }
        let password = std::fs::read_to_string(&bootstrap).unwrap();
        assert_eq!(password.chars().count(), 64);
        assert!(!password.chars().any(char::is_whitespace));

        let mut store = Store::open(&db).unwrap();
        let admin_login = login(&mut store, BOOTSTRAP_USERNAME, &password).unwrap();
        let admin_id = admin_login.user.user_id.clone();
        let token = admin_login.access_token.clone();
        assert_eq!(
            store.current_user(&token).unwrap().role,
            Role::Admin
        );
        let ops = store
            .create_user(
                Actor::Local,
                UserCreateRequest {
                    username: "ops".to_owned(),
                    password: "ops-pass-1234".to_owned(),
                    role: Role::Admin,
                },
                "req-ops",
            )
            .unwrap();
        store
            .update_user(
                Actor::Local,
                &ops.user_id,
                UserUpdateRequest {
                    role: Some(Role::Member),
                    enabled: None,
                },
                "req-ops-role",
            )
            .unwrap();
        drop(store);

        // Sessions and account state persist across a reopen.
        let mut store = Store::open(&db).unwrap();
        assert_eq!(
            store.current_user(&token).unwrap().user_id,
            admin_id
        );
        assert_eq!(
            store
                .get_user(Actor::Local, &ops.user_id, "req-ops-get")
                .unwrap()
                .role,
            Role::Member
        );
        let changed = store
            .change_password(
                &token,
                ChangePasswordRequest {
                    current_password: password.clone(),
                    new_password: "bootstrap-new-pass-1".to_owned(),
                },
            );
        assert_eq!(changed, Ok(()));
        assert!(!bootstrap.exists(), "bootstrap file must be removed");
        assert_eq!(
            store.current_user(&token),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert!(login(&mut store, BOOTSTRAP_USERNAME, &password).is_err());
        let new_token = login(&mut store, BOOTSTRAP_USERNAME, "bootstrap-new-pass-1")
            .unwrap()
            .access_token;
        drop(store);
        let mut store = Store::open(&db).unwrap();
        assert_eq!(
            store.current_user(&new_token).unwrap().user_id,
            admin_id
        );
        let reset = store
            .reset_password(
                Actor::Local,
                &admin_id,
                ResetPasswordRequest {
                    new_password: "bootstrap-reset-pass-1".to_owned(),
                },
                "req-reset-bootstrap",
            );
        assert_eq!(reset, Ok(()));
        assert!(!bootstrap.exists());
        assert!(login(&mut store, BOOTSTRAP_USERNAME, "bootstrap-new-pass-1").is_err());
        let reset_token = login(&mut store, BOOTSTRAP_USERNAME, "bootstrap-reset-pass-1")
            .unwrap()
            .access_token;
        assert_eq!(
            store.current_user(&reset_token).unwrap().user_id,
            admin_id
        );
        drop(store);

        // Deletion of a fresh bootstrap administrator removes its file and
        // retires its identifier, while a second admin keeps the protection.
        let db2 = directory.db("accounts-delete.sqlite3");
        let bootstrap2 = PathBuf::from(format!("{}.bootstrap", db2.to_string_lossy()));
        let mut store = Store::create(&db2).unwrap();
        assert!(bootstrap2.is_file());
        let password2 = std::fs::read_to_string(&bootstrap2).unwrap();
        let bootstrap_login = login(&mut store, BOOTSTRAP_USERNAME, &password2).unwrap();
        let bootstrap_id = bootstrap_login.user.user_id.clone();
        let bootstrap_token = bootstrap_login.access_token.clone();
        let second = store
            .create_user(
                Actor::Local,
                UserCreateRequest {
                    username: "second".to_owned(),
                    password: "second-pass-1".to_owned(),
                    role: Role::Admin,
                },
                "req-second",
            )
            .unwrap();
        store
            .delete_user(Actor::Local, &bootstrap_id, "req-delete-bootstrap")
            .unwrap();
        assert!(!bootstrap2.exists(), "bootstrap file must be removed");
        assert_eq!(
            store.current_user(&bootstrap_token),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        assert_eq!(
            store.get_user(Actor::Local, &bootstrap_id, "req-get-deleted"),
            Err(Error::Denied(Rejection::NotFound))
        );
        // Unrelated adjacent files are never removed by a non-bootstrap
        // password change, even after the bootstrap account is gone.
        std::fs::write(&bootstrap2, b"unrelated").unwrap();
        store
            .reset_password(
                Actor::Local,
                &second.user_id,
                ResetPasswordRequest {
                    new_password: "second-pass-2".to_owned(),
                },
                "req-reset-second",
            )
            .unwrap();
        assert_eq!(std::fs::read(&bootstrap2).unwrap(), b"unrelated");
        assert_eq!(
            store.delete_user(Actor::Local, &second.user_id, "req-delete-last"),
            Err(Error::Denied(Rejection::LastAdmin))
        );
    }

    #[test]
    fn bootstrap_cleanup_never_deletes_replaced_same_name_file() {
        let directory = TempDir::new();
        let db = directory.db("cleanup-ownership.sqlite3");
        let bootstrap = PathBuf::from(format!("{}.bootstrap", db.to_string_lossy()));
        let mut store = Store::create(&db).unwrap();
        let password = std::fs::read_to_string(&bootstrap).unwrap();
        let token = login(&mut store, BOOTSTRAP_USERNAME, &password)
            .unwrap()
            .access_token;
        store
            .create_user(
                Actor::Local,
                UserCreateRequest {
                    username: "second".to_owned(),
                    password: "second-pass-1".to_owned(),
                    role: Role::Admin,
                },
                "req-second",
            )
            .unwrap();

        // A same-name file that replaces the original bootstrap credential is
        // unrelated and must never be deleted by cleanup or startup retry.
        std::fs::write(&bootstrap, b"unrelated replacement").unwrap();
        store
            .change_password(
                &token,
                ChangePasswordRequest {
                    current_password: password.clone(),
                    new_password: "cleanup-new-pass-1".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(
            std::fs::read(&bootstrap).unwrap(),
            b"unrelated replacement"
        );
        drop(store);

        let mut store = Store::open(&db).unwrap();
        assert_eq!(
            std::fs::read(&bootstrap).unwrap(),
            b"unrelated replacement",
            "startup retry must not delete a replaced same-name file"
        );
        assert!(login(&mut store, BOOTSTRAP_USERNAME, "cleanup-new-pass-1").is_ok());
        let second_id = login(&mut store, "second", "second-pass-1")
            .unwrap()
            .user
            .user_id;
        store
            .delete_user(Actor::Local, &second_id, "req-delete-second")
            .unwrap();
        assert_eq!(
            std::fs::read(&bootstrap).unwrap(),
            b"unrelated replacement"
        );
    }
}
