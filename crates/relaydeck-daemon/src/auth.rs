use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use relaydeck_protocol::{
    ApiError, ApiResult, AuthLoginResult, AuthSessionInfo, AuthSessions, AuthStatus, ErrorCode,
};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

const AUTH_VERSION: u32 = 1;
const SESSION_IDLE_DAYS: i64 = 180;
const DEFAULT_PBKDF2_ITERATIONS: u32 = 600_000;
const SALT_BYTES: usize = 16;
const HASH_BYTES: usize = 32;
const SESSION_TOKEN_BYTES: usize = 32;
const MAX_DEVICE_NAME_CHARS: usize = 80;
const MIN_PASSWORD_CHARS: usize = 8;
const MAX_PASSWORD_CHARS: usize = 256;
const MAX_LOGIN_FAILURES: u32 = 5;
const LOGIN_BLOCK: Duration = Duration::from_secs(30);
const DEFAULT_PERSIST_INTERVAL: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone)]
pub(crate) struct AuthContext {
    pub(crate) session_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct AuthState {
    #[serde(default = "auth_version")]
    version: u32,
    #[serde(default)]
    password_hash: Option<String>,
    #[serde(default)]
    sessions: Vec<StoredSession>,
    #[serde(skip)]
    dirty: bool,
    #[serde(skip)]
    last_persist: Option<Instant>,
}

fn auth_version() -> u32 {
    AUTH_VERSION
}

impl Default for AuthState {
    fn default() -> Self {
        Self {
            version: AUTH_VERSION,
            password_hash: None,
            sessions: Vec::new(),
            dirty: false,
            last_persist: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSession {
    id: String,
    token_hash: String,
    device_name: String,
    created_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Default)]
struct LoginLimiter {
    failures: u32,
    blocked_until: Option<Instant>,
}

pub(crate) struct AuthStore {
    path: PathBuf,
    iterations: u32,
    persist_interval: Duration,
    state: Mutex<AuthState>,
    limiter: Mutex<LoginLimiter>,
}

impl AuthStore {
    pub(crate) fn load(path: PathBuf) -> anyhow::Result<Self> {
        Self::load_with_options(path, DEFAULT_PBKDF2_ITERATIONS, DEFAULT_PERSIST_INTERVAL)
    }

    fn load_with_options(
        path: PathBuf,
        iterations: u32,
        persist_interval: Duration,
    ) -> anyhow::Result<Self> {
        let state = if path.exists() {
            let content = std::fs::read(&path)?;
            let mut state: AuthState = serde_json::from_slice(&content)?;
            if state.version != AUTH_VERSION {
                anyhow::bail!(
                    "unsupported auth store version {} (expected {AUTH_VERSION})",
                    state.version
                );
            }
            state.dirty = false;
            state.last_persist = None;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
            }
            state
        } else {
            AuthState::default()
        };
        Ok(Self {
            path,
            iterations,
            persist_interval,
            state: Mutex::new(state),
            limiter: Mutex::new(LoginLimiter::default()),
        })
    }

    pub(crate) async fn configured(&self) -> bool {
        self.state.lock().await.password_hash.is_some()
    }

    pub(crate) async fn status(&self, authenticated: bool) -> AuthStatus {
        AuthStatus {
            configured: self.configured().await,
            authenticated,
        }
    }

    pub(crate) async fn setup(
        &self,
        password: &str,
        device_name: Option<&str>,
    ) -> ApiResult<AuthLoginResult> {
        validate_password(password)?;
        let mut state = self.state.lock().await;
        if state.password_hash.is_some() {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "password is already configured",
            ));
        }
        state.password_hash = Some(hash_password(password, self.iterations)?);
        state.sessions.clear();
        let result = create_session(&mut state, device_name)?;
        self.persist_locked(&mut state, true)?;
        Ok(result)
    }

    /// Configure the password from a local Unix-socket client.
    ///
    /// The CLI does not receive a bearer token, so creating a device session
    /// here would leave an unusable entry in the session list.
    pub(crate) async fn setup_password(&self, password: &str) -> ApiResult<()> {
        validate_password(password)?;
        let mut state = self.state.lock().await;
        if state.password_hash.is_some() {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "password is already configured",
            ));
        }
        state.password_hash = Some(hash_password(password, self.iterations)?);
        state.sessions.clear();
        self.persist_locked(&mut state, true)?;
        Ok(())
    }

    pub(crate) async fn login(
        &self,
        password: &str,
        device_name: Option<&str>,
    ) -> ApiResult<AuthLoginResult> {
        self.check_limiter().await?;
        let mut state = self.state.lock().await;
        let Some(stored) = state.password_hash.clone() else {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "password is not configured; run auth setup first",
            ));
        };
        if !verify_password(password, &stored) {
            drop(state);
            self.record_failure().await;
            return Err(ApiError::unauthorized());
        }
        self.reset_limiter().await;
        let result = create_session(&mut state, device_name)?;
        self.persist_locked(&mut state, true)?;
        Ok(result)
    }

    pub(crate) async fn authenticate(&self, token: &str) -> ApiResult<AuthContext> {
        if token.trim().is_empty() {
            return Err(ApiError::unauthorized());
        }
        let token_hash = token_hash(token);
        let mut state = self.state.lock().await;
        let now = Utc::now();
        let (context, expired) = {
            let Some(session) = state
                .sessions
                .iter_mut()
                .find(|session| session.token_hash == token_hash)
            else {
                return Err(ApiError::unauthorized());
            };
            if session.expires_at <= now {
                (
                    AuthContext {
                        session_id: session.id.clone(),
                    },
                    true,
                )
            } else {
                session.last_seen_at = now;
                session.expires_at = now + ChronoDuration::days(SESSION_IDLE_DAYS);
                (
                    AuthContext {
                        session_id: session.id.clone(),
                    },
                    false,
                )
            }
        };
        if expired {
            state
                .sessions
                .retain(|session| session.id != context.session_id);
            self.persist_locked(&mut state, true)?;
            return Err(ApiError::unauthorized());
        }
        state.dirty = true;
        self.persist_locked(&mut state, false)?;
        Ok(context)
    }

    pub(crate) async fn sessions(&self, current_id: Option<&str>) -> AuthSessions {
        let mut state = self.state.lock().await;
        let now = Utc::now();
        let before = state.sessions.len();
        state.sessions.retain(|session| session.expires_at > now);
        if state.sessions.len() != before {
            state.dirty = true;
            let _ = self.persist_locked(&mut state, true);
        }
        let mut sessions = state
            .sessions
            .iter()
            .map(|session| session_info(session, current_id == Some(session.id.as_str())))
            .collect::<Vec<_>>();
        sessions.sort_by_key(|session| std::cmp::Reverse(session.last_seen_at));
        AuthSessions { sessions }
    }

    pub(crate) async fn revoke(
        &self,
        id: &str,
        current_id: Option<&str>,
    ) -> ApiResult<relaydeck_protocol::AuthRevokeResult> {
        let mut state = self.state.lock().await;
        let before = state.sessions.len();
        state.sessions.retain(|session| session.id != id);
        let revoked = before - state.sessions.len();
        if revoked == 0 {
            return Err(ApiError::not_found("auth session"));
        }
        self.persist_locked(&mut state, true)?;
        Ok(relaydeck_protocol::AuthRevokeResult {
            revoked,
            current: current_id == Some(id),
        })
    }

    pub(crate) async fn revoke_others(
        &self,
        current_id: &str,
    ) -> ApiResult<relaydeck_protocol::AuthRevokeResult> {
        let mut state = self.state.lock().await;
        let before = state.sessions.len();
        state.sessions.retain(|session| session.id == current_id);
        let revoked = before - state.sessions.len();
        self.persist_locked(&mut state, true)?;
        Ok(relaydeck_protocol::AuthRevokeResult {
            revoked,
            current: false,
        })
    }

    pub(crate) async fn change_password(
        &self,
        current_password: &str,
        new_password: &str,
        current_id: Option<&str>,
    ) -> ApiResult<()> {
        validate_password(new_password)?;
        let mut state = self.state.lock().await;
        let Some(stored) = state.password_hash.clone() else {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "password is not configured",
            ));
        };
        if !verify_password(current_password, &stored) {
            return Err(ApiError::unauthorized());
        }
        state.password_hash = Some(hash_password(new_password, self.iterations)?);
        let now = Utc::now();
        if let Some(current_id) = current_id {
            state.sessions.retain(|session| session.id == current_id);
            if let Some(session) = state
                .sessions
                .iter_mut()
                .find(|session| session.id == current_id)
            {
                session.last_seen_at = now;
                session.expires_at = now + ChronoDuration::days(SESSION_IDLE_DAYS);
            }
        } else {
            state.sessions.clear();
        }
        self.persist_locked(&mut state, true)?;
        Ok(())
    }

    pub(crate) async fn flush(&self) -> anyhow::Result<()> {
        let mut state = self.state.lock().await;
        if state.dirty {
            self.persist_locked(&mut state, true)?;
        }
        Ok(())
    }

    async fn check_limiter(&self) -> ApiResult<()> {
        let limiter = self.limiter.lock().await;
        if limiter
            .blocked_until
            .is_some_and(|blocked| Instant::now() < blocked)
        {
            return Err(ApiError::new(
                ErrorCode::Unauthorized,
                "too many failed login attempts; try again later",
            ));
        }
        Ok(())
    }

    async fn record_failure(&self) {
        let mut limiter = self.limiter.lock().await;
        limiter.failures += 1;
        if limiter.failures >= MAX_LOGIN_FAILURES {
            limiter.failures = 0;
            limiter.blocked_until = Some(Instant::now() + LOGIN_BLOCK);
        }
    }

    async fn reset_limiter(&self) {
        let mut limiter = self.limiter.lock().await;
        limiter.failures = 0;
        limiter.blocked_until = None;
    }

    fn persist_locked(&self, state: &mut AuthState, force: bool) -> ApiResult<()> {
        let due = state
            .last_persist
            .is_none_or(|last| last.elapsed() >= self.persist_interval);
        if !force && !(state.dirty && due) {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&*state)
            .map_err(|error| ApiError::internal(format!("cannot encode auth store: {error}")))?;
        write_private_atomic(&self.path, &bytes)
            .map_err(|error| ApiError::internal(format!("cannot persist auth store: {error}")))?;
        state.dirty = false;
        state.last_persist = Some(Instant::now());
        Ok(())
    }
}

fn create_session(state: &mut AuthState, device_name: Option<&str>) -> ApiResult<AuthLoginResult> {
    let token = random_token()?;
    let now = Utc::now();
    let session = StoredSession {
        id: Uuid::new_v4().to_string(),
        token_hash: token_hash(&token),
        device_name: normalize_device_name(device_name),
        created_at: now,
        last_seen_at: now,
        expires_at: now + ChronoDuration::days(SESSION_IDLE_DAYS),
    };
    let info = session_info(&session, true);
    state.sessions.push(session);
    state.dirty = true;
    Ok(AuthLoginResult {
        token,
        session: info,
    })
}

fn session_info(session: &StoredSession, current: bool) -> AuthSessionInfo {
    AuthSessionInfo {
        id: session.id.clone(),
        device_name: session.device_name.clone(),
        created_at: session.created_at,
        last_seen_at: session.last_seen_at,
        expires_at: session.expires_at,
        current,
    }
}

fn normalize_device_name(value: Option<&str>) -> String {
    let value = value.unwrap_or_default().trim();
    if value.is_empty() {
        return "Unknown device".to_string();
    }
    value.chars().take(MAX_DEVICE_NAME_CHARS).collect()
}

fn validate_password(password: &str) -> ApiResult<()> {
    let length = password.chars().count();
    if length < MIN_PASSWORD_CHARS {
        return Err(ApiError::bad_request(format!(
            "password must contain at least {MIN_PASSWORD_CHARS} characters"
        )));
    }
    if length > MAX_PASSWORD_CHARS {
        return Err(ApiError::bad_request(format!(
            "password must contain at most {MAX_PASSWORD_CHARS} characters"
        )));
    }
    Ok(())
}

fn hash_password(password: &str, iterations: u32) -> ApiResult<String> {
    let mut salt = [0u8; SALT_BYTES];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| ApiError::internal("cannot generate password salt"))?;
    let mut hash = [0u8; HASH_BYTES];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(iterations).expect("PBKDF2 iterations must be non-zero"),
        &salt,
        password.as_bytes(),
        &mut hash,
    );
    Ok(format!(
        "pbkdf2-sha256${iterations}${}${}",
        URL_SAFE_NO_PAD.encode(salt),
        URL_SAFE_NO_PAD.encode(hash)
    ))
}

fn verify_password(password: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    if parts.next() != Some("pbkdf2-sha256") {
        return false;
    }
    let Some(iterations) = parts.next().and_then(|value| value.parse::<u32>().ok()) else {
        return false;
    };
    let Some(salt) = parts
        .next()
        .and_then(|value| URL_SAFE_NO_PAD.decode(value).ok())
    else {
        return false;
    };
    let Some(expected) = parts
        .next()
        .and_then(|value| URL_SAFE_NO_PAD.decode(value).ok())
    else {
        return false;
    };
    let Some(iterations) = NonZeroU32::new(iterations) else {
        return false;
    };
    pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        &salt,
        password.as_bytes(),
        &expected,
    )
    .is_ok()
}

fn random_token() -> ApiResult<String> {
    let mut bytes = [0u8; SESSION_TOKEN_BYTES];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| ApiError::internal("cannot generate session token"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn token_hash(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn write_private_atomic(path: &Path, content: &[u8]) -> anyhow::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("auth store path has no parent"))?;
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    use std::io::Write;
    temp.write_all(content)?;
    temp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    temp.persist(path)
        .map_err(|error| anyhow::anyhow!("cannot replace auth store: {}", error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn test_store(root: &TempDir) -> AuthStore {
        AuthStore::load_with_options(
            root.path().join("auth.json"),
            1_000,
            Duration::from_millis(0),
        )
        .expect("load auth store")
    }

    #[tokio::test]
    async fn setup_login_and_authenticate() {
        let root = TempDir::new().expect("tempdir");
        let store = test_store(&root);
        assert!(!store.configured().await);
        let setup = store
            .setup("correct horse", Some("test device"))
            .await
            .expect("setup");
        assert!(store.configured().await);
        assert!(setup.session.current);
        let context = store
            .authenticate(&setup.token)
            .await
            .expect("authenticate");
        assert_eq!(context.session_id, setup.session.id);
        let login = store
            .login("correct horse", Some("second device"))
            .await
            .expect("login");
        assert!(login.session.current);
        assert!(store.login("wrong password", None).await.is_err());
    }

    #[tokio::test]
    async fn local_setup_does_not_create_session() {
        let root = TempDir::new().expect("tempdir");
        let store = test_store(&root);
        store
            .setup_password("correct horse")
            .await
            .expect("setup password");
        assert!(store.configured().await);
        assert!(store.sessions(None).await.sessions.is_empty());
        assert!(store.login("correct horse", Some("web")).await.is_ok());
    }

    #[tokio::test]
    async fn sessions_slide_and_revoke() {
        let root = TempDir::new().expect("tempdir");
        let store = test_store(&root);
        let first = store
            .setup("correct horse", Some("first"))
            .await
            .expect("setup");
        let second = store
            .login("correct horse", Some("second"))
            .await
            .expect("login");
        let sessions = store.sessions(Some(&first.session.id)).await;
        assert_eq!(sessions.sessions.len(), 2);
        assert!(sessions.sessions.iter().any(|session| session.current));
        let revoked = store
            .revoke(&second.session.id, Some(&first.session.id))
            .await
            .expect("revoke");
        assert_eq!(revoked.revoked, 1);
        assert!(store.authenticate(&second.token).await.is_err());
        let others = store
            .revoke_others(&first.session.id)
            .await
            .expect("revoke others");
        assert_eq!(others.revoked, 0);
    }

    #[tokio::test]
    async fn expired_session_is_rejected_and_removed() {
        let root = TempDir::new().expect("tempdir");
        let store = test_store(&root);
        let login = store
            .setup("correct horse", Some("first"))
            .await
            .expect("setup");
        {
            let mut state = store.state.lock().await;
            state.sessions[0].expires_at = Utc::now() - ChronoDuration::seconds(1);
            store.persist_locked(&mut state, true).expect("persist");
        }
        assert!(store.authenticate(&login.token).await.is_err());
        assert!(store.sessions(None).await.sessions.is_empty());
    }

    #[tokio::test]
    async fn change_password_revokes_other_sessions() {
        let root = TempDir::new().expect("tempdir");
        let store = test_store(&root);
        let first = store
            .setup("correct horse", Some("first"))
            .await
            .expect("setup");
        let second = store
            .login("correct horse", Some("second"))
            .await
            .expect("login");
        store
            .change_password(
                "correct horse",
                "new correct horse",
                Some(&first.session.id),
            )
            .await
            .expect("change password");
        assert!(store.authenticate(&second.token).await.is_err());
        assert!(store.authenticate(&first.token).await.is_ok());
        assert!(store.login("new correct horse", None).await.is_ok());
    }

    #[tokio::test]
    async fn setup_conflicts_and_login_is_rate_limited() {
        let root = TempDir::new().expect("tempdir");
        let store = test_store(&root);
        store
            .setup("correct horse", Some("first"))
            .await
            .expect("setup");
        let conflict = store
            .setup("another password", Some("second"))
            .await
            .expect_err("second setup must fail");
        assert_eq!(conflict.code, ErrorCode::Conflict);

        for _ in 0..MAX_LOGIN_FAILURES {
            assert!(store.login("wrong password", None).await.is_err());
        }
        assert!(store.login("correct horse", None).await.is_err());
    }

    #[tokio::test]
    async fn authenticate_extends_idle_expiry() {
        let root = TempDir::new().expect("tempdir");
        let store = test_store(&root);
        let login = store
            .setup("correct horse", Some("first"))
            .await
            .expect("setup");
        let session_id = login.session.id.clone();
        let now = Utc::now();
        {
            let mut state = store.state.lock().await;
            let session = state
                .sessions
                .iter_mut()
                .find(|session| session.id == session_id)
                .expect("session");
            session.last_seen_at = now - ChronoDuration::days(30);
            session.expires_at = now + ChronoDuration::days(1);
        }
        store
            .authenticate(&login.token)
            .await
            .expect("authenticate");
        let state = store.state.lock().await;
        let session = state
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .expect("session");
        assert!(session.expires_at > now + ChronoDuration::days(179));
        assert!(session.last_seen_at > now - ChronoDuration::seconds(5));
    }

    #[tokio::test]
    async fn auth_store_round_trips_and_corruption_fails_closed() {
        let root = TempDir::new().expect("tempdir");
        let path = root.path().join("auth.json");
        {
            let store =
                AuthStore::load_with_options(path.clone(), 1_000, Duration::ZERO).expect("load");
            store
                .setup("correct horse", Some("first"))
                .await
                .expect("setup");
        }
        let store =
            AuthStore::load_with_options(path.clone(), 1_000, Duration::ZERO).expect("reload");
        assert!(store.configured().await);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        std::fs::write(&path, b"not json").expect("corrupt");
        assert!(AuthStore::load_with_options(path, 1_000, Duration::ZERO).is_err());
    }
}
