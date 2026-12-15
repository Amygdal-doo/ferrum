//! Which token a repository's forge requests use, and finding one that
//! works. In order: the repository's own token, the GitHub CLI account
//! chosen for it, the `gh` account remembered for it, then the host's token
//! (keychain or `gh`'s active account). When GitHub answers 401 / 403 / 404
//! for a project the token cannot read, every other `gh` account on the host
//! is tried; the first that can read it is remembered for that project.

use crate::{AppError, AppResult, AppServices};
use ferrumgit_credentials::CredentialStore;
use ferrumgit_domain::{
    ForgeHost, ForgeKind, GhRepoAccount, RepoEntry, RepoForge, Secret, TokenSource,
};
use ferrumgit_forge::auth::clean_token;
use ferrumgit_forge::gh::{GhRunner, gh_accounts, gh_runner, gh_token};
use ferrumgit_forge::{
    Api, Forge, ForgeError, ForgeRepo, ForgeResult, Method, RateLimits, ReqwestTransport,
    Transport, client,
};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Forge plumbing shared by all clones of [`AppServices`].
pub(crate) struct ForgeState {
    tokens: Arc<dyn CredentialStore>,
    transport: OnceLock<Result<Arc<dyn Transport>, String>>,
    gh: GhRunner,
    /// Rate-limit state per API base URL.
    limits: Mutex<HashMap<String, Arc<RateLimits>>>,
    /// Tokens read this session (saves keychain prompts and `gh` runs), by
    /// host, `host#login` (a `gh` account) or `host/owner/repo` (a repo's own).
    cache: Mutex<HashMap<String, Secret>>,
    /// `gh` accounts per host, read once per session.
    accounts: Mutex<HashMap<String, Vec<String>>>,
}

impl ForgeState {
    pub(crate) fn new(tokens: Arc<dyn CredentialStore>) -> Self {
        Self::with(tokens, OnceLock::new(), gh_runner())
    }

    fn with(
        tokens: Arc<dyn CredentialStore>,
        transport: OnceLock<Result<Arc<dyn Transport>, String>>,
        gh: GhRunner,
    ) -> Self {
        Self {
            tokens,
            transport,
            gh,
            limits: Mutex::default(),
            cache: Mutex::default(),
            accounts: Mutex::default(),
        }
    }

    fn transport(&self) -> AppResult<Arc<dyn Transport>> {
        self.transport
            .get_or_init(|| {
                ReqwestTransport::new()
                    .map(|t| Arc::new(t) as Arc<dyn Transport>)
                    .map_err(|e| e.to_string())
            })
            .clone()
            .map_err(AppError::Invalid)
    }

    fn limits(&self, api_url: &str) -> Arc<RateLimits> {
        self.limits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(api_url.to_owned())
            .or_default()
            .clone()
    }

    fn cached(&self, key: &str) -> Option<Secret> {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    fn remember(&self, key: &str, token: Option<Secret>) {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        match token {
            Some(t) => cache.insert(key.to_owned(), t),
            None => cache.remove(key),
        };
    }
}

/// Where a token came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Via {
    /// Saved in the keychain for this repository only.
    RepoToken,
    /// The `gh` account chosen in Repository settings.
    Chosen(String),
    /// The `gh` account that last worked for this repository.
    Remembered(String),
    /// The host's token from its source.
    Host(TokenSource),
}

impl Via {
    /// The `gh` login, when known.
    pub(crate) fn login(&self) -> Option<&str> {
        match self {
            Self::Chosen(l) | Self::Remembered(l) => Some(l),
            _ => None,
        }
    }

    /// Picked automatically, so another account may be tried.
    const fn may_switch(&self) -> bool {
        matches!(self, Self::Remembered(_) | Self::Host(_))
    }
}

pub(crate) struct Cred {
    pub(crate) token: Secret,
    pub(crate) via: Via,
    /// Its session-cache key.
    key: String,
}

fn blocking_err(e: tokio::task::JoinError) -> AppError {
    AppError::Credentials(e.to_string())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> AppResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(blocking_err)
}

fn no_token(repo: &ForgeRepo) -> AppError {
    ForgeError::NoToken {
        host: repo.host.clone(),
        hint: ferrumgit_forge::scope_hint(repo.kind).to_owned(),
    }
    .into()
}

impl AppServices {
    /// Uses `tokens` for forge tokens instead of the OS keychain (tests).
    #[must_use]
    pub fn with_token_store(mut self, tokens: Arc<dyn CredentialStore>) -> Self {
        self.forge = Arc::new(ForgeState::new(tokens));
        self
    }

    /// Sends forge API requests through `transport` (tests replay fixtures)
    /// and runs `gh` through `gh` (tests never run the real CLI).
    #[must_use]
    pub fn with_forge_transport(mut self, transport: Arc<dyn Transport>, gh: GhRunner) -> Self {
        let tokens = self.forge.tokens.clone();
        self.forge = Arc::new(ForgeState::with(tokens, OnceLock::from(Ok(transport)), gh));
        self
    }

    pub(crate) async fn token_source(&self, host: &str, kind: ForgeKind) -> AppResult<TokenSource> {
        if kind != ForgeKind::GitHub {
            return Ok(TokenSource::Keychain);
        }
        Ok(self
            .store
            .load_forge_hosts()
            .await?
            .into_iter()
            .find(|h| h.host == host)
            .map(|h| h.token_source)
            .unwrap_or_default())
    }

    async fn set_token_source(&self, host: &str, source: TokenSource) -> AppResult<()> {
        let mut hosts = self.store.load_forge_hosts().await?;
        hosts.retain(|h| h.host != host);
        if source != TokenSource::default() {
            hosts.push(ForgeHost {
                host: host.to_owned(),
                token_source: source,
            });
        }
        self.store.save_forge_hosts(&hosts).await?;
        Ok(())
    }

    /// A keychain entry (`host` or `host/owner/repo`), cached for the session.
    async fn keychain_token(&self, account: &str) -> AppResult<Option<Secret>> {
        if let Some(t) = self.forge.cached(account) {
            return Ok(Some(t));
        }
        let (state, key) = (self.forge.clone(), account.to_owned());
        let token = blocking(move || state.tokens.get(&key))
            .await?
            .map_err(|e| AppError::Credentials(e.to_string()))?
            .filter(|t| !t.trim().is_empty())
            .map(Secret::new);
        if let Some(t) = &token {
            self.forge.remember(account, Some(t.clone()));
        }
        Ok(token)
    }

    /// `gh auth token` for `login` (or the active account), cached.
    async fn gh_token(&self, host: &str, login: Option<&str>) -> AppResult<Option<Secret>> {
        let key = login.map_or_else(|| host.to_owned(), |l| format!("{host}#{l}"));
        if let Some(t) = self.forge.cached(&key) {
            return Ok(Some(t));
        }
        let (gh, h, l) = (
            self.forge.gh.clone(),
            host.to_owned(),
            login.map(str::to_owned),
        );
        let token = blocking(move || gh_token(&gh, &h, l.as_deref())).await?;
        if let Some(t) = &token {
            self.forge.remember(&key, Some(t.clone()));
        }
        Ok(token)
    }

    /// The accounts the GitHub CLI is logged in with on `host`, active first
    /// (read once per session; empty when gh is missing or logged out).
    pub async fn gh_accounts(&self, host: &str) -> AppResult<Vec<String>> {
        let cached = self
            .forge
            .accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(host)
            .cloned();
        match cached {
            Some(list) => Ok(list),
            None => self.refresh_gh_accounts(host).await,
        }
    }

    async fn refresh_gh_accounts(&self, host: &str) -> AppResult<Vec<String>> {
        let (gh, h) = (self.forge.gh.clone(), host.to_owned());
        let list = blocking(move || gh_accounts(&gh, &h)).await?;
        self.forge
            .accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host.to_owned(), list.clone());
        Ok(list)
    }

    async fn remembered_account(&self, repo: &ForgeRepo) -> AppResult<Option<String>> {
        let path = repo.path();
        Ok(self
            .store
            .load_gh_accounts()
            .await?
            .into_iter()
            .find(|a| a.host == repo.host && a.repo == path)
            .map(|a| a.login))
    }

    /// Remembers (or with `None` forgets) the `gh` account for `repo`.
    async fn remember_account(&self, repo: &ForgeRepo, login: Option<&str>) -> AppResult<()> {
        let path = repo.path();
        let mut all = self.store.load_gh_accounts().await?;
        all.retain(|a| !(a.host == repo.host && a.repo == path));
        if let Some(login) = login {
            all.push(GhRepoAccount {
                host: repo.host.clone(),
                repo: path,
                login: login.to_owned(),
            });
        }
        Ok(self.store.save_gh_accounts(&all).await?)
    }

    /// The token `repo` uses, with where it came from; `None` when there is none.
    pub(crate) async fn forge_cred(
        &self,
        repo: &ForgeRepo,
        forge: &RepoForge,
    ) -> AppResult<Option<Cred>> {
        let cred = |token, via, key: String| Some(Cred { token, via, key });
        let host = repo.host.as_str();
        if forge.own_token {
            let key = RepoForge::token_account(host, &repo.path());
            if let Some(t) = self.keychain_token(&key).await? {
                return Ok(cred(t, Via::RepoToken, key));
            }
        }
        if repo.kind == ForgeKind::GitHub {
            let chosen = forge.account.trim();
            if !chosen.is_empty() {
                let token = self.gh_token(host, Some(chosen)).await?;
                let key = format!("{host}#{chosen}");
                return Ok(token.and_then(|t| cred(t, Via::Chosen(chosen.to_owned()), key)));
            }
            if let Some(login) = self.remembered_account(repo).await? {
                if let Some(t) = self.gh_token(host, Some(&login)).await? {
                    let key = format!("{host}#{login}");
                    return Ok(cred(t, Via::Remembered(login), key));
                }
                self.remember_account(repo, None).await?;
            }
        }
        let source = self.token_source(host, repo.kind).await?;
        let token = match source {
            TokenSource::GhCli => self.gh_token(host, None).await?,
            TokenSource::Keychain => self.keychain_token(host).await?,
        };
        Ok(token.and_then(|t| cred(t, Via::Host(source), host.to_owned())))
    }

    fn api(&self, repo: &ForgeRepo, token: Secret) -> AppResult<Api> {
        Ok(Api::new(
            self.forge.transport()?,
            repo.kind,
            &repo.host,
            &repo.api_url,
            token,
            self.forge.limits(&repo.api_url),
        ))
    }

    /// Fails before any work when `entry` has no token.
    pub(crate) async fn require_token(&self, entry: &RepoEntry) -> AppResult<()> {
        let repo = self.forge_repo(entry).await?;
        match self.forge_cred(&repo, &entry.forge).await? {
            Some(_) => Ok(()),
            None => Err(no_token(&repo)),
        }
    }

    /// Runs `op` against `entry`'s forge. When GitHub says the token cannot
    /// read the project, another `gh` account that can is found, remembered
    /// and `op` runs again with it.
    pub(crate) async fn forge_call<T, F, Fut>(&self, entry: &RepoEntry, op: F) -> AppResult<T>
    where
        F: Fn(Arc<dyn Forge>) -> Fut,
        Fut: Future<Output = ForgeResult<T>>,
    {
        let repo = self.forge_repo(entry).await?;
        let cred = self
            .forge_cred(&repo, &entry.forge)
            .await?
            .ok_or_else(|| no_token(&repo))?;
        let run = |token: Secret| -> AppResult<Fut> {
            Ok(op(Arc::from(client(repo.clone(), self.api(&repo, token)?))))
        };
        let err = match run(cred.token.clone())?.await {
            Ok(v) => return Ok(v),
            Err(e) if e.is_access() => e,
            Err(e) => return Err(e.into()),
        };
        let unauthorized = matches!(err, ForgeError::Unauthorized { .. });
        if unauthorized {
            // A rejected token is forgotten so a new one is read next time.
            self.forge.remember(&cred.key, None);
        }
        if repo.kind != ForgeKind::GitHub || !cred.via.may_switch() {
            return Err(err.into());
        }
        // The project is readable: the request failed for another reason
        // (no such pull request, no merge rights).
        if !unauthorized && self.can_read(&repo, &cred.token).await {
            return Err(err.into());
        }
        let token = self.switch_account(&repo, &cred).await?;
        Ok(run(token)?.await?)
    }

    /// `GET /repos/{owner}/{repo}` succeeds with `token`.
    async fn can_read(&self, repo: &ForgeRepo, token: &Secret) -> bool {
        let Ok(api) = self.api(repo, token.clone()) else {
            return false;
        };
        let path = format!("/repos/{}/{}", repo.owner, repo.name);
        api.request(Method::Get, path, None).await.is_ok()
    }

    /// The first other `gh` account on the host that can read `repo`,
    /// remembered for it; else an error naming who was tried.
    async fn switch_account(&self, repo: &ForgeRepo, failed: &Cred) -> AppResult<Secret> {
        let host = repo.host.as_str();
        let mut tried = Vec::new();
        if failed.via == Via::Host(TokenSource::Keychain) {
            tried.push(format!("the token saved for {host}"));
        }
        for login in self.refresh_gh_accounts(host).await? {
            tried.push(format!("`{login}`"));
            if failed.via.login() == Some(login.as_str()) {
                continue;
            }
            let Some(token) = self.gh_token(host, Some(&login)).await? else {
                continue;
            };
            if token.expose() == failed.token.expose() || !self.can_read(repo, &token).await {
                continue;
            }
            tracing::info!(host, "using another GitHub CLI account for this repository");
            self.remember_account(repo, Some(&login)).await?;
            return Ok(token);
        }
        if matches!(failed.via, Via::Remembered(_)) {
            self.remember_account(repo, None).await?;
        }
        if tried.is_empty() {
            tried.push("the GitHub CLI login".to_owned());
        }
        Err(ForgeError::NoAccess {
            host: host.to_owned(),
            repo: repo.path(),
            tried: tried.join(", "),
        }
        .into())
    }

    /// Saves a personal access token for `host` in the OS keychain and uses it.
    pub async fn set_forge_token(&self, host: &str, token: &str) -> AppResult<()> {
        let token = clean_token(token).map_err(|m| AppError::Invalid(m.to_owned()))?;
        self.keychain_set(host, Some(&token)).await?;
        self.set_token_source(host, TokenSource::Keychain).await?;
        tracing::info!(host, "forge token saved to the keychain");
        Ok(())
    }

    /// Writes (or with `None` deletes) a keychain entry and the session cache.
    async fn keychain_set(&self, account: &str, token: Option<&str>) -> AppResult<()> {
        let (state, key, value) = (
            self.forge.clone(),
            account.to_owned(),
            token.map(str::to_owned),
        );
        blocking(move || match &value {
            Some(v) => state.tokens.set(&key, v),
            None => state.tokens.delete(&key),
        })
        .await?
        .map_err(|e| AppError::Credentials(e.to_string()))?;
        self.forge.remember(account, token.map(Secret::new));
        Ok(())
    }

    /// Uses `gh auth token --hostname <host>` for `host` (checked now, read on demand).
    pub async fn use_gh_cli(&self, host: &str) -> AppResult<()> {
        self.forge.remember(host, None);
        if self.gh_token(host, None).await?.is_none() {
            return Err(AppError::Invalid(format!(
                "The GitHub CLI has no login for {host}. Run `gh auth login --hostname {host}` in a terminal, or paste a token instead."
            )));
        }
        self.set_token_source(host, TokenSource::GhCli).await
    }

    /// Removes the stored token for `host` and stops using the `gh` CLI for it.
    pub async fn clear_forge_token(&self, host: &str) -> AppResult<()> {
        self.keychain_set(host, None).await?;
        self.set_token_source(host, TokenSource::Keychain).await
    }

    /// Saves a token used only for `entry`'s project (keychain account
    /// `host/owner/repo`); it wins over the host's token and `gh` accounts.
    pub async fn set_repo_token(&self, mut entry: RepoEntry, token: &str) -> AppResult<RepoEntry> {
        let token = clean_token(token).map_err(|m| AppError::Invalid(m.to_owned()))?;
        let repo = self.forge_repo(&entry).await?;
        let account = RepoForge::token_account(&repo.host, &repo.path());
        self.keychain_set(&account, Some(&token)).await?;
        entry.forge.own_token = true;
        self.store.save_repo(&entry).await?;
        tracing::info!(host = repo.host, "repository token saved to the keychain");
        Ok(entry)
    }

    /// Deletes `entry`'s own token; the host's token is used again.
    pub async fn clear_repo_token(&self, mut entry: RepoEntry) -> AppResult<RepoEntry> {
        let repo = self.forge_repo(&entry).await?;
        let account = RepoForge::token_account(&repo.host, &repo.path());
        self.keychain_set(&account, None).await?;
        entry.forge.own_token = false;
        self.store.save_repo(&entry).await?;
        Ok(entry)
    }
}
