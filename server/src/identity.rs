use std::collections::HashSet;
use std::fmt;

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Unexpected, Visitor};
use sha2::{Digest, Sha256};

use crate::foundation::{self, Error, Store};
use crate::policy::Rejection;

const TOKEN_SCHEMA: &str = "
CREATE TABLE tokens (
    token_digest TEXT PRIMARY KEY NOT NULL CHECK (length(token_digest) = 64),
    principal_id TEXT NOT NULL CHECK (length(CAST(principal_id AS BLOB)) > 0),
    roles TEXT NOT NULL,
    scopes TEXT NOT NULL,
    active INTEGER NOT NULL CHECK (active IN (0, 1))
);
";

const SCOPE_FIELDS: &[&str] = &["assignment_id", "cohort_id"];
const PROVISION_FIELDS: &[&str] = &["token", "principal_id", "roles", "scopes"];
const REVOKE_FIELDS: &[&str] = &["token"];

/// One explicitly authorized (assignment, cohort) scope tuple.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Scope {
    pub assignment_id: String,
    pub cohort_id: String,
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ScopeVisitor;

        impl<'de> Visitor<'de> for ScopeVisitor {
            type Value = Scope;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed scope object with fields assignment_id and cohort_id")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Scope, A::Error> {
                let mut assignment_id: Option<String> = None;
                let mut cohort_id: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "assignment_id" => {
                            if assignment_id.is_some() {
                                return Err(de::Error::duplicate_field("assignment_id"));
                            }
                            assignment_id = Some(map.next_value()?);
                        }
                        "cohort_id" => {
                            if cohort_id.is_some() {
                                return Err(de::Error::duplicate_field("cohort_id"));
                            }
                            cohort_id = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), SCOPE_FIELDS)),
                    }
                }
                let assignment_id =
                    assignment_id.ok_or_else(|| de::Error::missing_field("assignment_id"))?;
                let cohort_id = cohort_id.ok_or_else(|| de::Error::missing_field("cohort_id"))?;
                Ok(Scope {
                    assignment_id,
                    cohort_id,
                })
            }
        }

        deserializer.deserialize_map(ScopeVisitor)
    }
}

/// Operation permission category used for the role and scope checks.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Submit,
    Read,
    Review,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    RunSubmitter,
    Reviewer,
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RoleVisitor;

        impl Visitor<'_> for RoleVisitor {
            type Value = Role;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("role string \"run_submitter\" or \"reviewer\"")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Role, E> {
                match value {
                    "run_submitter" => Ok(Role::RunSubmitter),
                    "reviewer" => Ok(Role::Reviewer),
                    _ => Err(E::invalid_value(Unexpected::Str(value), &self)),
                }
            }
        }

        deserializer.deserialize_str(RoleVisitor)
    }
}

impl Action {
    fn permits(self, role: Role) -> bool {
        match self {
            Action::Submit => role == Role::RunSubmitter,
            Action::Read => matches!(role, Role::RunSubmitter | Role::Reviewer),
            Action::Review => role == Role::Reviewer,
        }
    }
}

/// Closed JSON input for `server token provision`; never derives `Debug` so
/// the raw token cannot be printed through the input type.
struct ProvisionInput {
    token: String,
    principal_id: String,
    roles: Vec<Role>,
    scopes: Vec<Scope>,
}

impl<'de> Deserialize<'de> for ProvisionInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProvisionVisitor;

        impl<'de> Visitor<'de> for ProvisionVisitor {
            type Value = ProvisionInput;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed provision object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ProvisionInput, A::Error> {
                let mut token: Option<String> = None;
                let mut principal_id: Option<String> = None;
                let mut roles: Option<Vec<Role>> = None;
                let mut scopes: Option<Vec<Scope>> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "token" => {
                            if token.is_some() {
                                return Err(de::Error::duplicate_field("token"));
                            }
                            token = Some(map.next_value()?);
                        }
                        "principal_id" => {
                            if principal_id.is_some() {
                                return Err(de::Error::duplicate_field("principal_id"));
                            }
                            principal_id = Some(map.next_value()?);
                        }
                        "roles" => {
                            if roles.is_some() {
                                return Err(de::Error::duplicate_field("roles"));
                            }
                            roles = Some(map.next_value()?);
                        }
                        "scopes" => {
                            if scopes.is_some() {
                                return Err(de::Error::duplicate_field("scopes"));
                            }
                            scopes = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), PROVISION_FIELDS)),
                    }
                }
                Ok(ProvisionInput {
                    token: token.ok_or_else(|| de::Error::missing_field("token"))?,
                    principal_id: principal_id
                        .ok_or_else(|| de::Error::missing_field("principal_id"))?,
                    roles: roles.ok_or_else(|| de::Error::missing_field("roles"))?,
                    scopes: scopes.ok_or_else(|| de::Error::missing_field("scopes"))?,
                })
            }
        }

        deserializer.deserialize_map(ProvisionVisitor)
    }
}

/// Closed JSON input for `server token revoke`; never derives `Debug`.
struct RevokeInput {
    token: String,
}

impl<'de> Deserialize<'de> for RevokeInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RevokeVisitor;

        impl<'de> Visitor<'de> for RevokeVisitor {
            type Value = RevokeInput;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a closed revoke object with field token")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<RevokeInput, A::Error> {
                let mut token: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "token" => {
                            if token.is_some() {
                                return Err(de::Error::duplicate_field("token"));
                            }
                            token = Some(map.next_value()?);
                        }
                        _ => return Err(de::Error::unknown_field(key.as_str(), REVOKE_FIELDS)),
                    }
                }
                Ok(RevokeInput {
                    token: token.ok_or_else(|| de::Error::missing_field("token"))?,
                })
            }
        }

        deserializer.deserialize_map(RevokeVisitor)
    }
}

struct ProvisionRecord {
    digest: String,
    principal_id: String,
    roles_json: String,
    scopes_json: String,
}

struct TokenRecord {
    principal_id: String,
    roles: String,
    scopes: String,
    active: i64,
}

struct AuthFailure {
    rejection: Rejection,
    event: &'static str,
    principal: Option<String>,
}

enum AuthDecision {
    Allow(String),
    Deny(AuthFailure),
}

/// Create the identity-owned token table inside the caller's bootstrap
/// transaction.
pub(crate) fn init(tx: &Transaction<'_>) -> Result<(), Error> {
    tx.execute_batch(TOKEN_SCHEMA)?;
    Ok(())
}

/// Validate provision input without touching the database.
pub fn validate_provision(input: &[u8]) -> Result<(), Error> {
    parse_provision(input).map(|_| ())
}

/// Validate revoke input without touching the database.
pub fn validate_revoke(input: &[u8]) -> Result<(), Error> {
    parse_revoke(input).map(|_| ())
}

impl Store {
    /// Provision one token record from strict JSON input, storing only the
    /// SHA-256 digest of the exact 64-character ASCII token.
    pub fn provision(&mut self, input: &[u8]) -> Result<(), Error> {
        let record = parse_provision(input)?;
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO tokens \
             (token_digest, principal_id, roles, scopes, active) \
             VALUES (?1, ?2, ?3, ?4, 1) \
             ON CONFLICT(token_digest) DO NOTHING",
            params![
                record.digest.as_str(),
                record.principal_id.as_str(),
                record.roles_json.as_str(),
                record.scopes_json.as_str()
            ],
        )?;
        if inserted == 0 {
            return Err(Error::TokenExists);
        }
        let request_id = new_request_id(&tx)?;
        foundation::audit(
            &tx,
            "token_provisioned",
            &request_id,
            Some(record.principal_id.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Revoke an existing token record, preserving the record and all fields
    /// other than the active state. Revoking an already revoked record is an
    /// idempotent success.
    pub fn revoke(&mut self, input: &[u8]) -> Result<(), Error> {
        let digest = parse_revoke(input)?;
        let at = now_ms()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let principal: Option<String> = tx
            .query_row(
                "SELECT principal_id FROM tokens WHERE token_digest = ?1",
                params![digest.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(principal) = principal else {
            return Err(Error::TokenNotFound);
        };
        tx.execute(
            "UPDATE tokens SET active = 0 WHERE token_digest = ?1",
            params![digest.as_str()],
        )?;
        let request_id = new_request_id(&tx)?;
        foundation::audit(
            &tx,
            "token_revoked",
            &request_id,
            Some(principal.as_str()),
            None,
            at,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Public authorization entry point. Success checks the stored role and
    /// explicit scope tuples; every denial is audited and committed in the
    /// same immediate transaction before returning `Error::Denied`.
    pub fn authorize(
        &mut self,
        token: &str,
        action: Action,
        scopes: &[Scope],
        request_id: &str,
        at: i64,
    ) -> Result<String, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        match authorize_inner(&tx, token, action, scopes)? {
            AuthDecision::Allow(principal) => {
                tx.commit()?;
                Ok(principal)
            }
            AuthDecision::Deny(failure) => {
                foundation::audit(
                    &tx,
                    failure.event,
                    request_id,
                    failure.principal.as_deref(),
                    None,
                    at,
                )?;
                tx.commit()?;
                Err(Error::Denied(failure.rejection))
            }
        }
    }
}

/// Authorize inside a caller-owned transaction without auditing. Callers audit
/// denials atomically in the same transaction.
pub(crate) fn authorize(
    tx: &Transaction<'_>,
    token: &str,
    action: Action,
    scopes: &[Scope],
) -> Result<String, Error> {
    match authorize_inner(tx, token, action, scopes)? {
        AuthDecision::Allow(principal) => Ok(principal),
        AuthDecision::Deny(failure) => Err(Error::Denied(failure.rejection)),
    }
}

/// Resolve the principal of an existing active or revoked token for denied
/// audit records. Missing, malformed, and unrecognized tokens have no
/// principal.
pub(crate) fn principal(tx: &Transaction<'_>, token: &str) -> Result<Option<String>, Error> {
    if !is_valid_token(token) {
        return Ok(None);
    }
    let digest = token_digest(token);
    let principal: Option<String> = tx
        .query_row(
            "SELECT principal_id FROM tokens WHERE token_digest = ?1",
            params![digest.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(principal)
}

fn authorize_inner(
    tx: &Transaction<'_>,
    token: &str,
    action: Action,
    scopes: &[Scope],
) -> Result<AuthDecision, Error> {
    if token.is_empty() {
        return Ok(AuthDecision::Deny(AuthFailure {
            rejection: Rejection::Unauthenticated,
            event: "auth_missing",
            principal: None,
        }));
    }
    if !is_valid_token(token) {
        return Ok(AuthDecision::Deny(AuthFailure {
            rejection: Rejection::Unauthenticated,
            event: "auth_invalid",
            principal: None,
        }));
    }

    let digest = token_digest(token);
    let record: Option<TokenRecord> = tx
        .query_row(
            "SELECT principal_id, roles, scopes, active \
             FROM tokens WHERE token_digest = ?1",
            params![digest.as_str()],
            |row| {
                Ok(TokenRecord {
                    principal_id: row.get(0)?,
                    roles: row.get(1)?,
                    scopes: row.get(2)?,
                    active: row.get(3)?,
                })
            },
        )
        .optional()?;
    let Some(record) = record else {
        return Ok(AuthDecision::Deny(AuthFailure {
            rejection: Rejection::Unauthenticated,
            event: "auth_invalid",
            principal: None,
        }));
    };
    if record.active != 1 {
        return Ok(AuthDecision::Deny(AuthFailure {
            rejection: Rejection::Unauthenticated,
            event: "auth_revoked",
            principal: Some(record.principal_id),
        }));
    }

    let roles: Vec<Role> = serde_json::from_str(&record.roles).map_err(|_| Error::Storage)?;
    let stored_scopes: Vec<Scope> =
        serde_json::from_str(&record.scopes).map_err(|_| Error::Storage)?;

    // Role check precedes scope so a wrong role is never concealed.
    if !roles.iter().any(|role| action.permits(*role)) {
        return Ok(AuthDecision::Deny(AuthFailure {
            rejection: Rejection::InsufficientRole,
            event: "auth_role_denied",
            principal: Some(record.principal_id),
        }));
    }

    if !covers(&stored_scopes, scopes) {
        let rejection = match action {
            Action::Submit => Rejection::ScopeDenied,
            Action::Read | Action::Review => Rejection::NotFound,
        };
        return Ok(AuthDecision::Deny(AuthFailure {
            rejection,
            event: "auth_scope_denied",
            principal: Some(record.principal_id),
        }));
    }

    Ok(AuthDecision::Allow(record.principal_id))
}

/// Explicit tuple coverage only: every requested tuple must be present in the
/// stored list and an empty request is never covered. No Cartesian product of
/// independent assignment and cohort sets is ever derived.
fn covers(stored: &[Scope], requested: &[Scope]) -> bool {
    !requested.is_empty()
        && requested.iter().all(|need| {
            stored.iter().any(|have| {
                have.assignment_id == need.assignment_id && have.cohort_id == need.cohort_id
            })
        })
}

fn parse_provision(input: &[u8]) -> Result<ProvisionRecord, Error> {
    let parsed: ProvisionInput = serde_json::from_slice(input).map_err(|_| Error::InvalidInput)?;
    if !is_valid_token(&parsed.token) || parsed.principal_id.is_empty() {
        return Err(Error::InvalidInput);
    }
    if parsed.roles.is_empty() || parsed.scopes.is_empty() {
        return Err(Error::InvalidInput);
    }

    let mut seen_roles = HashSet::new();
    for role in &parsed.roles {
        if !seen_roles.insert(*role) {
            return Err(Error::InvalidInput);
        }
    }
    let mut seen_scopes = HashSet::new();
    for scope in &parsed.scopes {
        if scope.assignment_id.is_empty() || scope.cohort_id.is_empty() {
            return Err(Error::InvalidInput);
        }
        if !seen_scopes.insert((scope.assignment_id.as_str(), scope.cohort_id.as_str())) {
            return Err(Error::InvalidInput);
        }
    }
    drop(seen_roles);
    drop(seen_scopes);

    let digest = token_digest(&parsed.token);
    let roles_json = serde_json::to_string(&parsed.roles).map_err(|_| Error::InvalidInput)?;
    let scopes_json = serde_json::to_string(&parsed.scopes).map_err(|_| Error::InvalidInput)?;
    Ok(ProvisionRecord {
        digest,
        principal_id: parsed.principal_id,
        roles_json,
        scopes_json,
    })
}

fn parse_revoke(input: &[u8]) -> Result<String, Error> {
    let parsed: RevokeInput = serde_json::from_slice(input).map_err(|_| Error::InvalidInput)?;
    if !is_valid_token(&parsed.token) {
        return Err(Error::InvalidInput);
    }
    Ok(token_digest(&parsed.token))
}

fn is_valid_token(token: &str) -> bool {
    token.len() == 64
        && token
            .as_bytes()
            .iter()
            .all(|byte| matches!(*byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// SHA-256 over the exact 64-character ASCII token string, never over decoded
/// bytes.
fn token_digest(token: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(token.as_bytes());
    let mut out = String::with_capacity(64);
    for &byte in digest.iter() {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn now_ms() -> Result<i64, Error> {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Error::Storage)?
        .as_millis();
    i64::try_from(millis).map_err(|_| Error::Storage)
}

fn new_request_id(tx: &Transaction<'_>) -> Result<String, Error> {
    let id: String = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const TOKEN_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const TOKEN_B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    const TOKEN_C: &str = "0011223344556677001122334455667700112233445566770011223344556677";
    const TOKEN_D: &str = "8899aabbccddeeff8899aabbccddeeff8899aabbccddeeff8899aabbccddeeff";
    const TOKEN_E: &str = "aaaabbbbccccddddaaaabbbbccccddddaaaabbbbccccddddaaaabbbbccccdddd";
    const TOKEN_UNKNOWN: &str = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";

    fn scope(assignment: &str, cohort: &str) -> Scope {
        Scope {
            assignment_id: assignment.to_string(),
            cohort_id: cohort.to_string(),
        }
    }

    fn provision_input(
        token: &str,
        principal: &str,
        roles: &[&str],
        scopes: &[(&str, &str)],
    ) -> Vec<u8> {
        let body = serde_json::json!({
            "token": token,
            "principal_id": principal,
            "roles": roles,
            "scopes": scopes
                .iter()
                .map(|(a, c)| serde_json::json!({
                    "assignment_id": a,
                    "cohort_id": c,
                }))
                .collect::<Vec<_>>(),
        });
        serde_json::to_vec(&body).unwrap()
    }

    fn revoke_input(token: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({ "token": token })).unwrap()
    }

    fn json_object(fields: &[(&str, &str)]) -> Vec<u8> {
        let body = fields
            .iter()
            .map(|(key, value)| format!("\"{key}\":{value}"))
            .collect::<Vec<_>>()
            .join(",");
        format!("{{{body}}}").into_bytes()
    }

    type AuditRow = (String, String, Option<String>, Option<String>, i64);

    fn audit_rows(store: &Store) -> Vec<AuditRow> {
        let mut stmt = store
            .conn
            .prepare("SELECT event, request_id, principal_id, run_id, at FROM audit ORDER BY id")
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn tokens_snapshot(store: &Store) -> Vec<(String, String, String, String, i64)> {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT token_digest, principal_id, roles, scopes, active \
                 FROM tokens ORDER BY token_digest",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn assert_raw_token_absent(store: &Store, token: &str) {
        let mut stmt = store
            .conn
            .prepare("SELECT token_digest, principal_id, roles, scopes FROM tokens")
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (digest, principal, roles, scopes) = row.unwrap();
            for value in [digest, principal, roles, scopes] {
                assert!(!value.contains(token));
            }
        }
        let mut stmt = store
            .conn
            .prepare(
                "SELECT event, request_id, COALESCE(principal_id, ''), \
                 COALESCE(run_id, '') FROM audit",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (event, request_id, principal, run_id) = row.unwrap();
            for value in [event, request_id, principal, run_id] {
                assert!(!value.contains(token));
            }
        }
    }

    fn decode_hex(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn provision_stores_digest_only_and_revoke_preserves_record() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let input = provision_input(
            TOKEN_A,
            "alice",
            &["run_submitter", "reviewer"],
            &[("a1", "c1"), ("a2", "c2")],
        );
        assert_eq!(store.provision(&input), Ok(()));

        let stored: (String, String, String, String, i64) = store
            .conn
            .query_row(
                "SELECT token_digest, principal_id, roles, scopes, active FROM tokens",
                [],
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
            .unwrap();
        let ascii_digest = format!("{:x}", Sha256::digest(TOKEN_A.as_bytes()));
        assert_eq!(stored.0, ascii_digest);
        assert_eq!(stored.0, token_digest(TOKEN_A));
        let decoded_digest = format!("{:x}", Sha256::digest(decode_hex(TOKEN_A)));
        assert_ne!(stored.0, decoded_digest);
        assert_eq!(stored.1, "alice");
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&stored.2).unwrap(),
            vec!["run_submitter", "reviewer"]
        );
        assert_eq!(
            serde_json::from_str::<Vec<Scope>>(&stored.3).unwrap(),
            vec![scope("a1", "c1"), scope("a2", "c2")]
        );
        assert_eq!(stored.4, 1);
        assert_raw_token_absent(&store, TOKEN_A);

        let rows = audit_rows(&store);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "token_provisioned");
        assert_eq!(rows[0].2.as_deref(), Some("alice"));

        let snapshot = tokens_snapshot(&store);
        assert_eq!(store.provision(&input), Err(Error::TokenExists));
        assert_eq!(tokens_snapshot(&store), snapshot);
        assert_eq!(audit_rows(&store).len(), 1);

        assert_eq!(store.revoke(&revoke_input(TOKEN_A)), Ok(()));
        let after: (String, String, String, i64) = store
            .conn
            .query_row(
                "SELECT principal_id, roles, scopes, active FROM tokens",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(after.0, "alice");
        assert_eq!(after.1, stored.2);
        assert_eq!(after.2, stored.3);
        assert_eq!(after.3, 0);
        let rows = audit_rows(&store);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].0, "token_revoked");
        assert_eq!(rows[1].2.as_deref(), Some("alice"));
        assert_raw_token_absent(&store, TOKEN_A);

        assert_eq!(store.revoke(&revoke_input(TOKEN_A)), Ok(()));
        let after_again: (String, String, String, i64) = store
            .conn
            .query_row(
                "SELECT principal_id, roles, scopes, active FROM tokens",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(after_again, after);

        let snapshot = tokens_snapshot(&store);
        let audit_count = audit_rows(&store).len();
        assert_eq!(store.provision(&input), Err(Error::TokenExists));
        assert_eq!(tokens_snapshot(&store), snapshot);
        assert_eq!(audit_rows(&store).len(), audit_count);

        assert_eq!(
            store.revoke(&revoke_input(TOKEN_UNKNOWN)),
            Err(Error::TokenNotFound)
        );
        assert_eq!(
            store.revoke(b"{\"token\":\"ABC\"}"),
            Err(Error::InvalidInput)
        );
        assert_eq!(tokens_snapshot(&store), snapshot);
        assert_eq!(audit_rows(&store).len(), audit_count);

        assert_eq!(
            store.provision(&provision_input(
                TOKEN_B,
                "bob",
                &["reviewer"],
                &[("a3", "c3")]
            )),
            Ok(())
        );
    }

    #[test]
    fn provision_and_revoke_inputs_are_closed_strict_and_duplicate_free() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let token_a = format!("\"{TOKEN_A}\"");
        let token_b = format!("\"{TOKEN_B}\"");
        let principal = "\"alice\"";
        let roles = "[\"reviewer\"]";
        let scopes = "[{\"assignment_id\":\"a1\",\"cohort_id\":\"c1\"}]";
        let baseline = json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", principal),
            ("roles", roles),
            ("scopes", scopes),
        ]);
        assert_eq!(validate_provision(&baseline), Ok(()));

        let mut invalid: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"   ".to_vec(),
            b"[]".to_vec(),
            b"\"str\"".to_vec(),
            b"null".to_vec(),
            b"{}".to_vec(),
            vec![0xff, 0xfe, 0xfd],
        ];
        let raw_baseline = String::from_utf8(baseline.clone()).unwrap();
        invalid.push(format!("{raw_baseline} trailing").into_bytes());
        invalid.push(format!("{raw_baseline}{{}}").into_bytes());
        invalid.push(format!("{raw_baseline}, ").into_bytes());

        let bad_tokens = [
            "\"\"".to_string(),
            "null".to_string(),
            "123".to_string(),
            format!("\"{}\"", TOKEN_A.to_uppercase()),
            format!("\"{}\"", &TOKEN_A[..63]),
            format!("\"{TOKEN_A}0\""),
            format!("\" {TOKEN_A}\""),
            format!("\"{TOKEN_A} \""),
            format!("\"{}g\"", &TOKEN_A[..63]),
        ];
        for bad_token in &bad_tokens {
            invalid.push(json_object(&[
                ("token", bad_token.as_str()),
                ("principal_id", principal),
                ("roles", roles),
                ("scopes", scopes),
            ]));
        }

        for missing in 0..4 {
            let mut fields = vec![
                ("token", token_a.as_str()),
                ("principal_id", principal),
                ("roles", roles),
                ("scopes", scopes),
            ];
            fields.remove(missing);
            invalid.push(json_object(&fields));
        }

        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", "null"),
            ("roles", roles),
            ("scopes", scopes),
        ]));
        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", "\"\""),
            ("roles", roles),
            ("scopes", scopes),
        ]));
        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", "7"),
            ("roles", roles),
            ("scopes", scopes),
        ]));

        for bad_roles in [
            "[]",
            "null",
            "\"reviewer\"",
            "[\"admin\"]",
            "[\"reviewer\",\"reviewer\"]",
            "[1]",
            "[\"run_submitter\",\"admin\"]",
        ] {
            invalid.push(json_object(&[
                ("token", token_a.as_str()),
                ("principal_id", principal),
                ("roles", bad_roles),
                ("scopes", scopes),
            ]));
        }

        let bad_scopes = [
            "[]",
            "null",
            "{}",
            "[{}]",
            "[{\"assignment_id\":\"\",\"cohort_id\":\"c1\"}]",
            "[{\"assignment_id\":\"a1\",\"cohort_id\":\"\"}]",
            "[{\"assignment_id\":\"a1\",\"cohort_id\":\"c1\"},{\"assignment_id\":\"a1\",\"cohort_id\":\"c1\"}]",
            "[{\"assignment_id\":\"a1\"}]",
            "[{\"cohort_id\":\"c1\"}]",
            "[{\"assignment_id\":\"a1\",\"cohort_id\":\"c1\",\"approved\":true}]",
            "[{\"assignment_id\":\"a1\",\"assignment_id\":\"a2\",\"cohort_id\":\"c1\"}]",
            "[{\"assignment_id\":7,\"cohort_id\":\"c1\"}]",
            "[\"a1\"]",
        ];
        for bad_scope in bad_scopes {
            invalid.push(json_object(&[
                ("token", token_a.as_str()),
                ("principal_id", principal),
                ("roles", roles),
                ("scopes", bad_scope),
            ]));
        }

        for extra in [
            ("cross_cohort_authorized", "true"),
            ("permitted_collaboration", "[]"),
            ("shared_sources", "[]"),
            ("cohort_memberships", "[]"),
            ("extra", "null"),
        ] {
            invalid.push(json_object(&[
                ("token", token_a.as_str()),
                ("principal_id", principal),
                ("roles", roles),
                ("scopes", scopes),
                extra,
            ]));
        }

        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("token", token_b.as_str()),
            ("principal_id", principal),
            ("roles", roles),
            ("scopes", scopes),
        ]));
        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", principal),
            ("principal_id", "\"bob\""),
            ("roles", roles),
            ("scopes", scopes),
        ]));
        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", principal),
            ("roles", roles),
            ("roles", roles),
            ("scopes", scopes),
        ]));
        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", principal),
            ("roles", roles),
            ("scopes", scopes),
            ("scopes", scopes),
        ]));

        for input in &invalid {
            assert_eq!(validate_provision(input), Err(Error::InvalidInput));
            assert_eq!(store.provision(input), Err(Error::InvalidInput));
        }
        assert!(tokens_snapshot(&store).is_empty());
        assert!(audit_rows(&store).is_empty());

        let padded = format!("\n {raw_baseline}\t\n");
        assert_eq!(validate_provision(padded.as_bytes()), Ok(()));
        assert_eq!(store.provision(padded.as_bytes()), Ok(()));
        assert_eq!(tokens_snapshot(&store).len(), 1);
        assert_eq!(audit_rows(&store).len(), 1);

        let revoke_a = format!("{{\"token\":{token_a}}}");
        assert_eq!(validate_revoke(revoke_a.as_bytes()), Ok(()));
        let revoke_invalid: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"[]".to_vec(),
            b"{}".to_vec(),
            format!("{{\"token\":{token_a},\"principal_id\":\"alice\"}}").into_bytes(),
            format!("{{\"token\":{token_a},\"token\":{token_b}}}").into_bytes(),
            format!("{{\"token\":{}}}\"", TOKEN_A.to_uppercase()).into_bytes(),
            format!("{{\"token\":{}}} trailing", token_a).into_bytes(),
            format!("{{\"token\":{token_a},").into_bytes(),
            format!("{{\"token\":{token_b}}}").into_bytes(),
        ];
        let snapshot = tokens_snapshot(&store);
        let denials_before = audit_rows(&store).len();
        for input in &revoke_invalid[..revoke_invalid.len() - 1] {
            assert_eq!(validate_revoke(input), Err(Error::InvalidInput));
            assert_eq!(store.revoke(input), Err(Error::InvalidInput));
        }
        let unknown = &revoke_invalid[revoke_invalid.len() - 1];
        assert_eq!(validate_revoke(unknown), Ok(()));
        assert_eq!(store.revoke(unknown), Err(Error::TokenNotFound));
        assert_eq!(tokens_snapshot(&store), snapshot);
        assert_eq!(audit_rows(&store).len(), denials_before);
    }

    #[test]
    fn positional_arrays_tagged_roles_escaped_keys_and_nul_ids() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        let token_a = format!("\"{TOKEN_A}\"");
        let scopes = "[{\"assignment_id\":\"a1\",\"cohort_id\":\"c1\"}]";

        // Positional arrays are not accepted as objects at any level.
        let mut invalid = vec![
            format!("[{token_a},\"alice\",[\"reviewer\"],{scopes}]").into_bytes(),
            json_object(&[
                ("token", token_a.as_str()),
                ("principal_id", "\"alice\""),
                ("roles", "[\"reviewer\"]"),
                ("scopes", "[[\"a1\",\"c1\"]]"),
            ]),
            format!("[{token_a}]").into_bytes(),
        ];

        // Role entries must be plain strings, never tagged objects or arrays.
        for roles in [
            "[{\"run_submitter\":null}]",
            "[{\"reviewer\":null}]",
            "[{\"Reviewer\":null}]",
            "[{\"run_submitter\":[]}]",
            "[[\"reviewer\"]]",
            "[\"Reviewer\"]",
            "[7]",
            "[null]",
        ] {
            invalid.push(json_object(&[
                ("token", token_a.as_str()),
                ("principal_id", "\"alice\""),
                ("roles", roles),
                ("scopes", scopes),
            ]));
        }

        // Duplicate and unknown keys are caught even when escaped.
        invalid.push(
            format!(
                "{{\"token\":{token_a},\"tok\\u0065n\":{token_a},\"principal_id\":\"alice\",\"roles\":[\"reviewer\"],\"scopes\":{scopes}}}"
            )
            .into_bytes(),
        );
        invalid.push(
            format!(
                "{{\"token\":{token_a},\"principal_id\":\"alice\",\"roles\":[\"reviewer\"],\"scopes\":{scopes},\"\\u0065xtra\":true}}"
            )
            .into_bytes(),
        );
        invalid.push(json_object(&[
            ("token", token_a.as_str()),
            ("principal_id", "\"alice\""),
            ("roles", "[\"reviewer\"]"),
            (
                "scopes",
                "[{\"assignment_id\":\"a1\",\"assignment_\\u0069d\":\"a2\",\"cohort_id\":\"c1\"}]",
            ),
        ]));

        for input in &invalid {
            assert_eq!(validate_provision(input), Err(Error::InvalidInput));
            assert_eq!(store.provision(input), Err(Error::InvalidInput));
        }
        let revoke_positional = format!("[{token_a}]").into_bytes();
        let revoke_unknown_escaped =
            format!("{{\"tok\\u0065n\":{token_a},\"extra\":1}}").into_bytes();
        for input in [&revoke_positional, &revoke_unknown_escaped] {
            assert_eq!(validate_revoke(input), Err(Error::InvalidInput));
            assert_eq!(store.revoke(input), Err(Error::InvalidInput));
        }
        assert!(tokens_snapshot(&store).is_empty());
        assert!(audit_rows(&store).is_empty());

        // A NUL-only principal_id is a non-empty Id and must not be measured
        // as empty by SQLite TEXT length truncation.
        let nul_input = provision_input(TOKEN_A, "\u{0000}", &["reviewer"], &[("a1", "c1")]);
        assert_eq!(validate_provision(&nul_input), Ok(()));
        assert_eq!(store.provision(&nul_input), Ok(()));
        let stored_principal: String = store
            .conn
            .query_row("SELECT principal_id FROM tokens", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored_principal, "\u{0000}");

        // Only token_digest conflicts are ignored; other constraint failures
        // surface as storage errors instead of being reported as TokenExists.
        let mut conflict_store = Store::create(Path::new(":memory:")).unwrap();
        conflict_store
            .conn
            .execute_batch("CREATE UNIQUE INDEX test_unique_principal ON tokens(principal_id)")
            .unwrap();
        assert_eq!(
            conflict_store.provision(&provision_input(
                TOKEN_A,
                "same-principal",
                &["reviewer"],
                &[("a1", "c1")]
            )),
            Ok(())
        );
        let snapshot = tokens_snapshot(&conflict_store);
        let audit_before = audit_rows(&conflict_store).len();
        assert_eq!(
            conflict_store.provision(&provision_input(
                TOKEN_B,
                "same-principal",
                &["reviewer"],
                &[("a1", "c1")]
            )),
            Err(Error::Storage)
        );
        assert_eq!(tokens_snapshot(&conflict_store), snapshot);
        assert_eq!(audit_rows(&conflict_store).len(), audit_before);
    }

    #[test]
    fn authorization_enforces_roles_explicit_tuples_and_no_cross_product() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        store
            .provision(&provision_input(
                TOKEN_A,
                "alice",
                &["run_submitter"],
                &[("a1", "c1")],
            ))
            .unwrap();
        store
            .provision(&provision_input(
                TOKEN_B,
                "bob",
                &["reviewer"],
                &[("a2", "c2")],
            ))
            .unwrap();
        store
            .provision(&provision_input(
                TOKEN_C,
                "carol",
                &["run_submitter", "reviewer"],
                &[("a1", "c1"), ("a2", "c2")],
            ))
            .unwrap();
        store
            .provision(&provision_input(
                TOKEN_D,
                "dave",
                &["run_submitter"],
                &[("a1", "c1"), ("a2", "c2")],
            ))
            .unwrap();
        store
            .provision(&provision_input(
                TOKEN_E,
                "erin",
                &["run_submitter"],
                &[("a1", "c1")],
            ))
            .unwrap();

        let check =
            |store: &mut Store, token: &str, action: Action, scopes: &[Scope], request: &str| {
                store.authorize(token, action, scopes, request, 10)
            };

        assert_eq!(
            check(
                &mut store,
                TOKEN_A,
                Action::Submit,
                &[scope("a1", "c1")],
                "r1"
            ),
            Ok("alice".to_string())
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_A,
                Action::Read,
                &[scope("a1", "c1")],
                "r2"
            ),
            Ok("alice".to_string())
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_A,
                Action::Review,
                &[scope("a1", "c1")],
                "r3"
            ),
            Err(Error::Denied(Rejection::InsufficientRole))
        );

        assert_eq!(
            check(
                &mut store,
                TOKEN_B,
                Action::Submit,
                &[scope("a2", "c2")],
                "r4"
            ),
            Err(Error::Denied(Rejection::InsufficientRole))
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_B,
                Action::Read,
                &[scope("a2", "c2")],
                "r5"
            ),
            Ok("bob".to_string())
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_B,
                Action::Review,
                &[scope("a2", "c2")],
                "r6"
            ),
            Ok("bob".to_string())
        );

        for action in [Action::Submit, Action::Read, Action::Review] {
            assert_eq!(
                check(&mut store, TOKEN_C, action, &[scope("a1", "c1")], "r7"),
                Ok("carol".to_string())
            );
            assert_eq!(
                check(&mut store, TOKEN_C, action, &[scope("a2", "c2")], "r8"),
                Ok("carol".to_string())
            );
        }

        assert_eq!(
            check(
                &mut store,
                TOKEN_D,
                Action::Submit,
                &[scope("a1", "c1"), scope("a2", "c2")],
                "r9"
            ),
            Ok("dave".to_string())
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_D,
                Action::Submit,
                &[scope("a1", "c1"), scope("a1", "c9")],
                "r10"
            ),
            Err(Error::Denied(Rejection::ScopeDenied))
        );

        // Two stored tuples never imply their Cartesian product.
        assert_eq!(
            check(
                &mut store,
                TOKEN_D,
                Action::Submit,
                &[scope("a1", "c2")],
                "r11"
            ),
            Err(Error::Denied(Rejection::ScopeDenied))
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_D,
                Action::Submit,
                &[scope("a2", "c1")],
                "r12"
            ),
            Err(Error::Denied(Rejection::ScopeDenied))
        );

        // A single stored tuple does not authorize either coordinate alone.
        assert_eq!(
            check(
                &mut store,
                TOKEN_E,
                Action::Submit,
                &[scope("a1", "c2")],
                "r13"
            ),
            Err(Error::Denied(Rejection::ScopeDenied))
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_E,
                Action::Submit,
                &[scope("a2", "c1")],
                "r14"
            ),
            Err(Error::Denied(Rejection::ScopeDenied))
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_E,
                Action::Submit,
                &[scope("c1", "a1")],
                "r15"
            ),
            Err(Error::Denied(Rejection::ScopeDenied))
        );

        // Empty scope is rejected, never vacuously allowed.
        assert_eq!(
            check(&mut store, TOKEN_C, Action::Submit, &[], "r16"),
            Err(Error::Denied(Rejection::ScopeDenied))
        );
        assert_eq!(
            check(&mut store, TOKEN_C, Action::Read, &[], "r17"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert_eq!(
            check(&mut store, TOKEN_C, Action::Review, &[], "r18"),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert_eq!(
            check(&mut store, TOKEN_B, Action::Submit, &[], "r19"),
            Err(Error::Denied(Rejection::InsufficientRole))
        );

        // Role denial precedes scope denial.
        assert_eq!(
            check(
                &mut store,
                TOKEN_A,
                Action::Review,
                &[scope("z9", "z9")],
                "r20"
            ),
            Err(Error::Denied(Rejection::InsufficientRole))
        );
        assert_eq!(
            check(
                &mut store,
                TOKEN_B,
                Action::Submit,
                &[scope("z9", "z9")],
                "r21"
            ),
            Err(Error::Denied(Rejection::InsufficientRole))
        );
    }

    #[test]
    fn concealment_and_audit_distinguish_authentication_and_authorization_causes() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        store
            .provision(&provision_input(
                TOKEN_A,
                "pat",
                &["run_submitter", "reviewer"],
                &[("a1", "c1")],
            ))
            .unwrap();
        store
            .provision(&provision_input(
                TOKEN_B,
                "rosa",
                &["run_submitter"],
                &[("a1", "c1")],
            ))
            .unwrap();
        store
            .provision(&provision_input(
                TOKEN_C,
                "vera",
                &["run_submitter"],
                &[("a1", "c1")],
            ))
            .unwrap();
        store.revoke(&revoke_input(TOKEN_C)).unwrap();
        let audit_before = audit_rows(&store).len();

        let cases = [
            (
                TOKEN_A,
                Action::Read,
                scope("a9", "c9"),
                Rejection::NotFound,
                "auth_scope_denied",
                Some("pat"),
            ),
            (
                TOKEN_A,
                Action::Review,
                scope("a9", "c9"),
                Rejection::NotFound,
                "auth_scope_denied",
                Some("pat"),
            ),
            (
                TOKEN_A,
                Action::Submit,
                scope("a9", "c9"),
                Rejection::ScopeDenied,
                "auth_scope_denied",
                Some("pat"),
            ),
            (
                TOKEN_B,
                Action::Review,
                scope("a1", "c1"),
                Rejection::InsufficientRole,
                "auth_role_denied",
                Some("rosa"),
            ),
            (
                "",
                Action::Read,
                scope("a1", "c1"),
                Rejection::Unauthenticated,
                "auth_missing",
                None,
            ),
            (
                "not-a-token",
                Action::Read,
                scope("a1", "c1"),
                Rejection::Unauthenticated,
                "auth_invalid",
                None,
            ),
            (
                TOKEN_UNKNOWN,
                Action::Read,
                scope("a1", "c1"),
                Rejection::Unauthenticated,
                "auth_invalid",
                None,
            ),
            (
                TOKEN_C,
                Action::Submit,
                scope("a1", "c1"),
                Rejection::Unauthenticated,
                "auth_revoked",
                Some("vera"),
            ),
            (
                TOKEN_C,
                Action::Review,
                scope("a9", "c9"),
                Rejection::Unauthenticated,
                "auth_revoked",
                Some("vera"),
            ),
        ];

        for (index, (token, action, requested, rejection, event, principal)) in
            cases.into_iter().enumerate()
        {
            let at = 100 + index as i64;
            let request_id = format!("req-{index}");
            assert_eq!(
                store.authorize(token, action, &[requested], &request_id, at),
                Err(Error::Denied(rejection))
            );
            let rows = audit_rows(&store);
            assert_eq!(rows.len(), audit_before + index + 1);
            let last = rows.last().unwrap();
            assert_eq!(last.0, event);
            assert_eq!(last.1, request_id);
            assert_eq!(last.2.as_deref(), principal);
            assert_eq!(last.3, None);
            assert_eq!(last.4, at);
        }

        // Both out-of-scope read and review conceal as the same NotFound.
        assert_eq!(
            store.authorize(TOKEN_A, Action::Read, &[scope("a9", "c9")], "req-x", 1),
            Err(Error::Denied(Rejection::NotFound))
        );
        assert_eq!(
            store.authorize(TOKEN_A, Action::Review, &[scope("a9", "c9")], "req-y", 2),
            Err(Error::Denied(Rejection::NotFound))
        );

        for token in [TOKEN_A, TOKEN_B, TOKEN_C] {
            assert_raw_token_absent(&store, token);
        }
    }

    #[test]
    fn authorization_failure_auditing_is_atomic_and_state_preserving() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        store
            .provision(&provision_input(
                TOKEN_A,
                "alice",
                &["run_submitter", "reviewer"],
                &[("a1", "c1")],
            ))
            .unwrap();
        let snapshot = tokens_snapshot(&store);
        let audit_before = audit_rows(&store).len();

        assert_eq!(
            store.authorize(
                TOKEN_A,
                Action::Submit,
                &[scope("a1", "c9")],
                "req-denied",
                555
            ),
            Err(Error::Denied(Rejection::ScopeDenied))
        );
        assert_eq!(tokens_snapshot(&store), snapshot);
        let rows = audit_rows(&store);
        assert_eq!(rows.len(), audit_before + 1);
        assert_eq!(rows.last().unwrap().0, "auth_scope_denied");
        assert_eq!(rows.last().unwrap().1, "req-denied");
        assert_eq!(rows.last().unwrap().2.as_deref(), Some("alice"));
        assert_eq!(rows.last().unwrap().4, 555);

        // The internal helper never audits on its own; a caller transaction
        // that rolls back leaves neither state nor audit changes behind.
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            authorize(&tx, TOKEN_A, Action::Read, &[scope("a1", "c9")]),
            Err(Error::Denied(Rejection::NotFound))
        );
        foundation::audit(
            &tx,
            "auth_scope_denied",
            "req-rolled-back",
            Some("alice"),
            None,
            556,
        )
        .unwrap();
        assert_eq!(
            authorize(&tx, TOKEN_A, Action::Review, &[scope("a1", "c1")]),
            Ok("alice".to_string())
        );
        assert_eq!(
            authorize(&tx, TOKEN_A, Action::Review, &[scope("z1", "z1")]),
            Err(Error::Denied(Rejection::NotFound))
        );
        tx.rollback().unwrap();
        assert_eq!(audit_rows(&store).len(), audit_before + 1);
        assert_eq!(tokens_snapshot(&store), snapshot);

        // Committing the same pattern persists exactly the caller's audit row.
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            authorize(&tx, TOKEN_A, Action::Submit, &[scope("a1", "c9")]),
            Err(Error::Denied(Rejection::ScopeDenied))
        );
        let in_tx_rows: i64 = tx
            .query_row("SELECT COUNT(*) FROM audit", [], |row| row.get(0))
            .unwrap();
        assert_eq!(in_tx_rows as usize, audit_before + 1);
        foundation::audit(
            &tx,
            "auth_scope_denied",
            "req-committed",
            Some("alice"),
            None,
            557,
        )
        .unwrap();
        tx.commit().unwrap();
        let rows = audit_rows(&store);
        assert_eq!(rows.len(), audit_before + 2);
        assert_eq!(rows.last().unwrap().1, "req-committed");
        assert_eq!(rows.last().unwrap().2.as_deref(), Some("alice"));
        assert_eq!(tokens_snapshot(&store), snapshot);

        // Failed provisioning also leaves no partial record or audit row.
        let audit_count = rows.len();
        assert_eq!(
            store.provision(&provision_input(
                TOKEN_A,
                "other",
                &["reviewer"],
                &[("a9", "c9")]
            )),
            Err(Error::TokenExists)
        );
        assert_eq!(tokens_snapshot(&store), snapshot);
        assert_eq!(audit_rows(&store).len(), audit_count);
    }

    #[test]
    fn principal_resolves_existing_and_revoked_tokens_only() {
        let mut store = Store::create(Path::new(":memory:")).unwrap();
        store
            .provision(&provision_input(
                TOKEN_A,
                "alice",
                &["reviewer"],
                &[("a1", "c1")],
            ))
            .unwrap();

        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(principal(&tx, TOKEN_A), Ok(Some("alice".to_string())));
        assert_eq!(principal(&tx, TOKEN_UNKNOWN), Ok(None));
        assert_eq!(principal(&tx, ""), Ok(None));
        assert_eq!(principal(&tx, "bad"), Ok(None));
        tx.rollback().unwrap();

        store.revoke(&revoke_input(TOKEN_A)).unwrap();
        let tx = store
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(principal(&tx, TOKEN_A), Ok(Some("alice".to_string())));
        assert_eq!(
            authorize(&tx, TOKEN_A, Action::Review, &[scope("a1", "c1")]),
            Err(Error::Denied(Rejection::Unauthenticated))
        );
        tx.rollback().unwrap();
    }
}
