//! GitHub client: GraphQL and REST over HTTPS (spec/events#polling-and-rate-limits).
//!
//! Rules built in here:
//!
//! - A GraphQL answer with HTTP 200 and an `errors` array is a failure.
//!   `extensions.warnings` is not.
//! - GitHub's "temporary conflict" on a write is retried at most 3 times with backoff,
//!   then it is an error (exit 3).
//! - Conditional requests (ETag) for feeds; a 304 is a distinct result, never an error.
//! - The token comes from the env file of the agent (`agent.env`, `--env-file`), else from
//!   `GH_TOKEN` / `GITHUB_TOKEN`, else from `gh auth token` (see `token.rs` for the order). Each
//!   client holds its own token; no process global holds it. It is never stored in a config
//!   file, never printed, and `Debug` redacts it.

pub(crate) mod api;
pub(crate) mod board;
pub(crate) mod checks;
pub(crate) mod comments;
pub(crate) mod hosting;
pub(crate) mod identity;
pub(crate) mod paging;
pub(crate) mod projects;
pub(crate) mod record;
pub(crate) mod setup;
mod token;
pub mod write_cap;

pub use token::{TEST_GH_AUTH_TOKEN_ENV, resolve_owner_token, resolve_token};

use reqwest::blocking::Client as Http;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, USER_AGENT};
use serde_json::{Value, json};
use std::fmt;
use std::time::Duration;

/// An API token. Never shown in `Debug` or `Display`.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub fn new(s: impl Into<String>) -> Self {
        Token(s.into())
    }
    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

// re-export; new code imports from base
use crate::base::BackendError;

/// The `login` of a `GET /user` answer. A missing or empty login is a shape error: a check
/// that cannot read the login must fail, never pass.
fn parse_viewer_login(body: &Value) -> Result<String, BackendError> {
    match body.get("login").and_then(Value::as_str) {
        Some(l) if !l.is_empty() => Ok(l.to_string()),
        _ => Err(BackendError::Shape("GET /user has no login".into())),
    }
}

pub use crate::backend::optional;

/// HTTP 422 whose error list says `already_exists` (a duplicate label). Any other 422 is a
/// real validation failure and must not be mistaken for "reuse".
pub fn is_already_exists(e: &BackendError) -> bool {
    matches!(e, BackendError::Http { status: 422, message, .. } if message.contains("already_exists"))
}

/// True if a GraphQL/REST message is GitHub's transient write conflict.
pub fn is_temporary_conflict(text: &str) -> bool {
    text.contains("temporary conflict")
}

/// Judge one GraphQL HTTP answer. Returns the `data` object.
///
/// Pure, so it can be tested without a network.
pub fn parse_graphql(status: u16, body: &str) -> Result<Value, BackendError> {
    if status == 401 {
        return Err(BackendError::Auth(format!("HTTP 401: {}", snippet(body))));
    }
    if status != 200 {
        return Err(BackendError::Http {
            status,
            message: snippet(body),
            accepted_permissions: None,
        });
    }
    let v: Value = serde_json::from_str(body).map_err(|e| {
        BackendError::Shape(format!("GraphQL body is not JSON ({e}): {}", snippet(body)))
    })?;
    let Some(obj) = v.as_object() else {
        return Err(BackendError::Shape(format!(
            "GraphQL body is not an object: {}",
            snippet(body)
        )));
    };
    if let Some(errs) = obj.get("errors") {
        let empty = errs.as_array().is_some_and(Vec::is_empty) || errs.is_null();
        if !empty {
            return Err(graphql_errors(errs));
        }
    }
    match obj.get("data") {
        Some(d) if d.is_object() => Ok(d.clone()),
        _ => Err(BackendError::Shape(
            "GraphQL answer has no `data` object".into(),
        )),
    }
}

/// How many distinct GraphQL error messages are printed before "and N more".
const MAX_GRAPHQL_MESSAGES: usize = 3;

/// Turn the `errors` value of a GraphQL answer into one error.
///
/// GitHub answers a token without a needed scope with one `INSUFFICIENT_SCOPES` error per
/// field, each with the same message. Those become `BackendError::InsufficientScopes`. Other errors
/// are deduplicated (order kept) and capped at `MAX_GRAPHQL_MESSAGES`.
fn graphql_errors(errs: &Value) -> BackendError {
    let Some(list) = errs.as_array() else {
        return BackendError::GraphQl(errs.to_string());
    };
    let mut needed: Vec<String> = Vec::new();
    let mut granted: Vec<String> = Vec::new();
    let mut scope_error = false;
    let mut others: Vec<String> = Vec::new();
    for e in list {
        let msg = e
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("(no message)");
        let typed = e.get("type").and_then(Value::as_str) == Some("INSUFFICIENT_SCOPES");
        if let Some((n, g)) = typed.then(|| parse_scope_message(msg)).flatten() {
            scope_error = true;
            for s in n {
                if !needed.contains(&s) {
                    needed.push(s);
                }
            }
            for s in g {
                if !granted.contains(&s) {
                    granted.push(s);
                }
            }
            continue;
        }
        if !others.iter().any(|m| m == msg) {
            others.push(msg.to_string());
        }
    }
    if scope_error {
        let other = cap_messages(others);
        return BackendError::InsufficientScopes {
            needed,
            granted,
            other,
        };
    }
    BackendError::GraphQl(cap_messages(others).join("; "))
}

/// The first `MAX_GRAPHQL_MESSAGES` messages, then one entry "and N more".
fn cap_messages(mut msgs: Vec<String>) -> Vec<String> {
    if msgs.len() > MAX_GRAPHQL_MESSAGES {
        let more = msgs.len() - MAX_GRAPHQL_MESSAGES;
        msgs.truncate(MAX_GRAPHQL_MESSAGES);
        msgs.push(format!("and {more} more"));
    }
    msgs
}

/// The quoted names of the first `[...]` list after `marker`.
fn quoted_list(text: &str, marker: &str) -> Option<Vec<String>> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let open = rest.find('[')?;
    let close = open + rest[open..].find(']')?;
    Some(
        rest[open + 1..close]
            .split(',')
            .map(|s| s.trim().trim_matches(|c| c == '\'' || c == '"').to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

/// `(needed, granted)` from the message of an `INSUFFICIENT_SCOPES` error:
/// "... requires one of the following scopes: ['read:project'], but your token has only been
/// granted the: ['gist', 'repo'] scopes. ...".
fn parse_scope_message(msg: &str) -> Option<(Vec<String>, Vec<String>)> {
    let needed = quoted_list(msg, "requires one of the following scopes")?;
    let granted = quoted_list(msg, "only been granted the").unwrap_or_default();
    if needed.is_empty() {
        return None;
    }
    Some((needed, granted))
}

fn snippet(s: &str) -> String {
    if let Some(page) = html_page(s) {
        return page;
    }
    let t: String = s.chars().take(300).collect();
    t.replace('\n', " ")
}

/// An HTML body (the error page of a proxy or of GitHub itself) as a few words: `HTML page`,
/// with the text of its `<title>` when it has one. `None`: the text is no HTML page. The raw
/// page is never part of an error text.
fn html_page(s: &str) -> Option<String> {
    let head: String = s.trim_start().chars().take(4096).collect();
    let lower = head.to_ascii_lowercase();
    if !(lower.starts_with("<!doctype html") || lower.starts_with("<html")) {
        return None;
    }
    // the lower-case copy has the same byte offsets: only ASCII letters change
    let title = lower.find("<title").and_then(|at| {
        let open = at + lower[at..].find('>')? + 1;
        let end = open + lower[open..].find("</title")?;
        let words: Vec<&str> = head[open..end].split_whitespace().collect();
        let text: String = words.join(" ").chars().take(80).collect();
        (!text.is_empty()).then_some(text)
    });
    Some(match title {
        Some(t) => format!("HTML page \"{t}\""),
        None => "HTML page".to_string(),
    })
}

/// Run `f`; on a temporary conflict, wait and run it again, at most `max_retries` times.
/// `sleep` is a parameter so tests do not wait.
pub fn retry_conflict<T>(
    max_retries: u32,
    mut sleep: impl FnMut(Duration),
    mut f: impl FnMut() -> Result<T, BackendError>,
) -> Result<T, BackendError> {
    let mut attempt = 0;
    loop {
        match f() {
            Err(BackendError::GraphQl(m)) | Err(BackendError::Http { message: m, .. })
                if is_temporary_conflict(&m) =>
            {
                if attempt >= max_retries {
                    return Err(BackendError::ConflictExhausted(m));
                }
                sleep(Duration::from_millis(500 * (1u64 << attempt)));
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// Attempts for a transient failure (the first try plus two retries).
pub const TRANSIENT_ATTEMPTS: u32 = 3;
/// Waits before the 2nd and 3rd attempt: 7 s in all.
const TRANSIENT_WAITS: [u64; 2] = [2, 5];

/// A failure that may go away: transport errors (connect, send, timeout, reset) and HTTP
/// 500, 502, 503, 504. GitHub answers 500 for faults that end by themselves, so 500 counts
/// too. An auth error, a 4xx, a GraphQL error or a bad shape is never transient.
///
/// A transient error does not say whether the request was applied. So only a call that a
/// repeat cannot double-apply is repeated ([`retry_transient`]), and a comment post looks for
/// its comment before it posts again (`feed::post_once_safely`).
pub fn is_transient(e: &BackendError) -> bool {
    e.is_transient()
}

/// The waits for a rate limit in one call. More limit answers than this are the error.
const LIMIT_WAITS: u32 = 3;
/// The longest wait that a rate limit answer may name and the call still waits, in seconds. A
/// longer one is the error at once: the caller decides (`monitor` and `wake` come back later).
const LIMIT_MAX_WAIT: u64 = 60;
/// The wait for a secondary rate limit answer that names no time. GitHub: "wait for at least
/// one minute before retrying" (REST docs, "Rate limits for the REST API", "Exceeding the
/// rate limit").
const SECONDARY_WAIT: u64 = 60;

/// A rate limit answer: which limit, and the seconds until the next request is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub what: &'static str,
    pub wait: u64,
}

/// Is this answer a rate limit answer? GitHub sends 403 or 429 for one, and says the wait in
/// this order: the `retry-after` header (seconds); `x-ratelimit-remaining: 0` with the reset
/// time in `x-ratelimit-reset` (the primary limit); or only a message that names a secondary
/// rate limit, which means one minute. A 429 that says nothing more is a limit answer too, with
/// one minute. Any other 403 is no limit answer (for example a 403 for a missing permission).
/// `now` is Unix seconds.
///
/// Pure, so it can be tested without a network.
pub fn limit_of(status: u16, headers: &HeaderMap, body: &str, now: i64) -> Option<Limit> {
    if status != 403 && status != 429 {
        return None;
    }
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let secondary = body.to_ascii_lowercase().contains("secondary rate limit");
    if let Some(wait) = header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()) {
        let what = if secondary {
            "secondary rate limit"
        } else {
            "rate limit"
        };
        return Some(Limit { what, wait });
    }
    if header("x-ratelimit-remaining").map(str::trim) == Some("0") {
        let reset = header("x-ratelimit-reset")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(0);
        return Some(Limit {
            what: "primary rate limit",
            wait: reset.saturating_sub(now).clamp(1, 3600) as u64,
        });
    }
    if secondary {
        return Some(Limit {
            what: "secondary rate limit",
            wait: SECONDARY_WAIT,
        });
    }
    (status == 429).then_some(Limit {
        what: "rate limit",
        wait: SECONDARY_WAIT,
    })
}

/// One HTTP answer with its body read.
struct Answer {
    status: u16,
    headers: HeaderMap,
    text: String,
}

/// Run `f` up to `attempts` times while it fails with a transient error. `sleep` is a
/// parameter so tests do not wait. When the attempts are used up the error keeps its kind
/// (exit 3) and its text names the number of attempts.
///
/// ONLY for calls that a repeat cannot double-apply: reads, and idempotent writes.
pub fn retry_transient<T>(
    attempts: u32,
    mut sleep: impl FnMut(Duration),
    mut f: impl FnMut() -> Result<T, BackendError>,
) -> Result<T, BackendError> {
    let mut n = 0;
    loop {
        n += 1;
        match f() {
            Err(e) if is_transient(&e) => {
                if n >= attempts {
                    return Err(with_attempts(e, n));
                }
                let w = TRANSIENT_WAITS[(n as usize - 1).min(TRANSIENT_WAITS.len() - 1)];
                eprintln!(
                    "crewboard: transient GitHub failure, attempt {n} of {attempts}: {e}; retrying in {w} s"
                );
                sleep(Duration::from_secs(w));
            }
            other => return other,
        }
    }
}

/// The error with "(after N attempts)" in its text; the kind stays.
pub fn with_attempts(e: BackendError, n: u32) -> BackendError {
    if n <= 1 {
        return e;
    }
    match e {
        BackendError::Network(m) => BackendError::Network(format!("{m} (after {n} attempts)")),
        BackendError::Http {
            status,
            message,
            accepted_permissions,
        } => BackendError::Http {
            status,
            message: format!("{message} (after {n} attempts)"),
            accepted_permissions,
        },
        other => other,
    }
}

/// Mutations that give the same result when sent twice (a field value, the text of a draft, a
/// collaborator role, adding an issue that is already on the board).
///
/// Not in the list, on purpose: `updateProjectV2Field` (a second send of an option list with a
/// new option can make that option again, with a new id; `Board::write_options` reads the
/// options back and its caller runs the command again) and `pinIssue` (a second pin of a
/// pinned issue can be an error although the pin is there; `init` reads the pins first, so a
/// second run says "ok").
const IDEMPOTENT_MUTATIONS: &[&str] = &[
    "updateProjectV2ItemFieldValue",
    "clearProjectV2ItemFieldValue",
    "updateProjectV2DraftIssue",
    "updateProjectV2Collaborators",
    "addProjectV2ItemById",
];

/// May this GraphQL document be sent again after a transient failure? Every query: yes. A
/// mutation: only if every mutation field it calls is idempotent. An unknown field counts
/// as not repeatable.
pub fn graphql_is_repeatable(query: &str) -> bool {
    if !is_mutation(query) {
        return true;
    }
    let names = mutation_names(query);
    !names.is_empty()
        && names
            .iter()
            .all(|n| IDEMPOTENT_MUTATIONS.contains(&n.as_str()))
}

/// A REST path without its query, for the count file of the write cap.
fn path_only(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

/// Is this GraphQL document a mutation (a write)?
fn is_mutation(query: &str) -> bool {
    query.trim_start().starts_with("mutation")
}

/// The mutation fields that a GraphQL document calls (the names before `(input:`).
fn mutation_names(query: &str) -> Vec<String> {
    let q = query.trim_start();
    q.match_indices("(input:")
        .map(|(i, _)| {
            q[..i]
                .chars()
                .rev()
                .take_while(|c| c.is_alphanumeric())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        })
        .collect()
}

/// The REST budget that the headers of an answer name: the requests left and the reset time,
/// for the resource `core` (an answer without `x-ratelimit-resource` counts as `core`).
fn budget_of(headers: &HeaderMap) -> Option<(u64, i64)> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
    };
    if header("x-ratelimit-resource").is_some_and(|r| r != "core") {
        return None;
    }
    Some((
        header("x-ratelimit-remaining")?.parse().ok()?,
        header("x-ratelimit-reset")?.parse().ok()?,
    ))
}

/// A REST answer.
#[derive(Debug, Clone)]
pub struct Rest {
    pub etag: Option<String>,
    pub link_next: Option<String>,
    pub body: Value,
}

/// Answer of a conditional GET.
#[derive(Debug, Clone)]
pub enum Conditional {
    /// HTTP 304: nothing changed. Costs no primary rate limit.
    NotModified,
    Modified(Rest),
}

pub use crate::backend::identity::RateLimit;

/// The environment variable that moves the API to a local server (tests with a fake GitHub).
/// Only a build with debug assertions reads it ([`test_api_base`]).
pub const API_BASE_ENV: &str = "CREWBOARD_API_BASE";
const DEFAULT_API_BASE: &str = "https://api.github.com";

/// The loopback base of a test fake: `CREWBOARD_API_BASE` (process environment or env file),
/// checked by [`parse_api_base`]. Only a build with debug assertions (the builds of
/// `cargo test`) reads it; a release build ignores it and always uses `https://api.github.com`.
/// `None`: the variable is not set, is empty, or the build is a release build.
pub fn test_api_base() -> Result<Option<String>, BackendError> {
    checked_test_base(cfg!(debug_assertions), crate::agent_env::var(API_BASE_ENV))
}

/// [`test_api_base`] for the value `raw`; `debug` says whether the build has debug assertions.
fn checked_test_base(debug: bool, raw: Option<String>) -> Result<Option<String>, BackendError> {
    match raw {
        Some(v) if debug && !v.trim().is_empty() => parse_api_base(&v).map(Some),
        _ => Ok(None),
    }
}

/// Check a `CREWBOARD_API_BASE` value. Only `http://` with the host `127.0.0.1`, `localhost`
/// or `[::1]` (and an optional port) is accepted, so the token can never go to a foreign
/// host. Anything else is a configuration error (exit 4).
pub fn parse_api_base(raw: &str) -> Result<String, BackendError> {
    let bad = |why: &str| {
        BackendError::Auth(format!(
            "{API_BASE_ENV}={raw:?} is refused: {why}. Only http://127.0.0.1, http://localhost or http://[::1] (optional port) is allowed, so the token never leaves this machine"
        ))
    };
    let v = raw.trim();
    let Some(rest) = v.strip_prefix("http://") else {
        return Err(bad("the scheme must be http"));
    };
    let rest = rest.trim_end_matches('/');
    if rest.contains(['/', '?', '#', '@', '\\']) || rest.chars().any(char::is_whitespace) {
        return Err(bad("no path, query, user or fragment is allowed"));
    }
    let (host, port) = if let Some(r) = rest.strip_prefix('[') {
        match r.split_once(']') {
            Some((h, p)) => (
                format!("[{h}]"),
                p.strip_prefix(':').or(p.is_empty().then_some("")),
            ),
            None => return Err(bad("bad IPv6 host")),
        }
    } else {
        match rest.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (rest.to_string(), Some("")),
        }
    };
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]") {
        return Err(bad("the host is not a loopback host"));
    }
    match port {
        Some(p) if p.is_empty() || (p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit())) => {}
        _ => return Err(bad("bad port")),
    }
    Ok(format!("http://{rest}"))
}

pub struct Client {
    http: Http,
    token: Token,
    base: String,
    /// Login of the token's account, read once per run (`GET /user`).
    viewer: std::sync::OnceLock<String>,
    /// The user id of the token's account (`id` of `GET /user`), read with the login.
    viewer_id: std::sync::OnceLock<Option<u64>>,
    /// The `x-oauth-scopes` header of the last REST answer that had one. Only a classic token
    /// gets it; a fine-grained token never does (`doctor --setup`).
    oauth_scopes: std::sync::Mutex<Option<String>>,
    /// The REST budget that the last REST answer named: `x-ratelimit-remaining` and
    /// `x-ratelimit-reset` (Unix seconds) of the resource `core`. No request is made for it.
    rest_budget: std::sync::Mutex<Option<(u64, i64)>>,
    /// Longest single wait of a retry or rate-limit backoff. `None` in production. `Client::new`
    /// sets it only when [`test_api_base`] names a loopback fake, so a test that makes
    /// the fake answer 502 or 429 does not wait seconds for real.
    sleep_cap: Option<Duration>,
    /// The write cap of a wake ([`write_cap`]); empty outside a wake or without
    /// `max_writes_per_wake`. The context sets it when it loads (`ctx::Ctx::load`).
    write_cap: std::sync::OnceLock<write_cap::WriteCap>,
}

/// The cap of one backoff wait while `CREWBOARD_API_BASE` is set (the test fake).
const FAKE_SLEEP_CAP: Duration = Duration::from_millis(50);

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Client {{ base: {}, token: <redacted> }}", self.base)
    }
}

fn next_link(headers: &HeaderMap) -> Option<String> {
    let link = headers.get("link")?.to_str().ok()?;
    link.split(',').find_map(|part| {
        let (url, rel) = part.split_once(';')?;
        if rel.contains("rel=\"next\"") {
            Some(
                url.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_string(),
            )
        } else {
            None
        }
    })
}

/// Add the proxy settings of the env file that the process environment does not have.
fn with_file_proxies(
    mut b: reqwest::blocking::ClientBuilder,
    env: &crate::agent_env::AgentEnv,
) -> Result<reqwest::blocking::ClientBuilder, BackendError> {
    let entries = env.proxy_entries(&crate::agent_env::caller_has);
    let no_proxy = entries
        .iter()
        .find(|(k, _)| k == "no_proxy")
        .and_then(|(_, v)| reqwest::NoProxy::from_string(v));
    for (kind, url) in entries.iter().filter(|(k, _)| k != "no_proxy") {
        let bad = |_| BackendError::Network(format!("{kind} in the env file is not a proxy URL"));
        let p = match kind.as_str() {
            "https_proxy" => reqwest::Proxy::https(url),
            "http_proxy" => reqwest::Proxy::http(url),
            _ => reqwest::Proxy::all(url),
        }
        .map_err(bad)?;
        b = b.proxy(p.no_proxy(no_proxy.clone()));
    }
    Ok(b)
}

impl Client {
    pub fn new(token: Token) -> Result<Self, BackendError> {
        let fake = test_api_base()?;
        let base = fake.clone().unwrap_or_else(|| DEFAULT_API_BASE.to_string());
        let mut client = Client::with_base(token, base)?;
        if fake.is_some() {
            client.sleep_cap = Some(FAKE_SLEEP_CAP);
        }
        Ok(client)
    }

    /// A client for the API base `raw_base`, checked like `CREWBOARD_API_BASE` (loopback only).
    /// Tests that call the library use it, so they do not change the process environment.
    pub fn for_base(token: Token, raw_base: &str) -> Result<Self, BackendError> {
        Client::with_base(token, parse_api_base(raw_base)?)
    }

    /// Wait `d`, at most `sleep_cap` (see there). The retry functions take this as their
    /// `sleep` parameter.
    fn sleep(&self, d: Duration) {
        crate::clock::pause(self.sleep_cap.map_or(d, |cap| d.min(cap)));
    }

    fn with_base(token: Token, base: String) -> Result<Self, BackendError> {
        let mut builder = Http::builder().timeout(Duration::from_secs(40));
        // reqwest reads the proxy variables of the process itself; the ones of the env file are
        // not in the process environment, so they are given here
        if let Some(env) = crate::agent_env::current() {
            builder = with_file_proxies(builder, env)?;
        }
        let http = builder
            .build()
            .map_err(|e| BackendError::Network(e.to_string()))?;
        Ok(Client {
            http,
            token,
            base,
            viewer: std::sync::OnceLock::new(),
            viewer_id: std::sync::OnceLock::new(),
            oauth_scopes: std::sync::Mutex::new(None),
            rest_budget: std::sync::Mutex::new(None),
            sleep_cap: None,
            write_cap: std::sync::OnceLock::new(),
        })
    }

    /// Count and cap the writes of this client ([`write_cap`]). The first cap set stays.
    pub fn set_write_cap(&self, cap: write_cap::WriteCap) {
        if self.write_cap.set(cap).is_err() {
            // a cap is set already: it stays, with its count of this command
        }
    }

    /// This command is the one escape of the write cap: `ask` on the agent's own ticket. Does
    /// nothing without a cap.
    pub fn open_write_cap_escape(&self) {
        if let Some(c) = self.write_cap.get() {
            c.open_escape();
        }
    }

    /// Check the command before its first write, also a write that the cap does not count
    /// (the own `State`): refused at the cap ([`write_cap::WriteCap::admit`]). Does nothing
    /// without a cap.
    pub fn admit_writes(&self) -> Result<(), BackendError> {
        match self.write_cap.get() {
            Some(c) => c.admit(),
            None => Ok(()),
        }
    }

    /// Does a write cap count the writes of this client?
    pub fn write_cap_active(&self) -> bool {
        self.write_cap.get().is_some()
    }

    /// Check and count one write before it is sent ([`write_cap`]); `what` names it.
    fn before_write(&self, what: impl FnOnce() -> String) -> Result<(), BackendError> {
        match self.write_cap.get() {
            Some(c) => c.before_write(&what()),
            None => Ok(()),
        }
    }

    /// The scopes of a classic token, from the `x-oauth-scopes` header of the last REST answer
    /// (for example `project, repo`). `None`: no answer had the header yet, or the token is
    /// fine-grained (GitHub shows no scopes for it).
    /// The REST requests that the account has left and when the budget is full again (Unix
    /// seconds), as the last REST answer said. `None`: no answer named them yet.
    pub fn rest_budget_seen(&self) -> Option<(u64, i64)> {
        self.rest_budget.lock().ok().and_then(|g| *g)
    }

    pub fn oauth_scopes(&self) -> Option<String> {
        self.oauth_scopes.lock().ok().and_then(|g| g.clone())
    }

    /// The login of the account the token belongs to (`GET /user`), cached for the run.
    pub fn viewer_login(&self) -> Result<String, BackendError> {
        if let Some(v) = self.viewer.get() {
            return Ok(v.clone());
        }
        let r = self.get("user")?;
        let login = parse_viewer_login(&r.body)?;
        // a second set (another thread read it first) keeps the first value, as `viewer` does
        self.viewer_id
            .set(r.body.get("id").and_then(serde_json::Value::as_u64))
            .ok();
        Ok(self.viewer.get_or_init(|| login).clone())
    }

    /// The user id of the account the token belongs to, read with [`Client::viewer_login`].
    /// `None` when the answer had no id.
    pub fn viewer_id(&self) -> Result<Option<u64>, BackendError> {
        self.viewer_login()?;
        Ok(self.viewer_id.get().copied().flatten())
    }

    fn request(&self, method: reqwest::Method, url: &str) -> reqwest::blocking::RequestBuilder {
        self.http
            .request(method, url)
            .header(AUTHORIZATION, format!("Bearer {}", self.token.expose()))
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header(USER_AGENT, concat!("crewboard/", env!("CARGO_PKG_VERSION")))
    }

    /// The full URL for `path`. A relative path goes under the base. An absolute URL is
    /// followed only when it starts with `<base>/`. Any other absolute URL is an error that
    /// names its host, so the token never goes to a host that an answer names.
    fn url(&self, path: &str) -> Result<String, BackendError> {
        let lower = path.get(..8).unwrap_or(path).to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Ok(format!("{}/{}", self.base, path.trim_start_matches('/')));
        }
        if path.starts_with(&format!("{}/", self.base)) {
            return Ok(path.to_string());
        }
        let host = reqwest::Url::parse(path)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| "(unreadable host)".to_string());
        Err(BackendError::Shape(format!(
            "refused to follow an absolute URL on host {host}: only URLs under {}/ are followed, and no request was sent",
            self.base
        )))
    }

    /// GraphQL call. Returns the `data` object. Retries a temporary conflict 3 times.
    pub fn graphql(&self, query: &str, variables: Value) -> Result<Value, BackendError> {
        if is_mutation(query) {
            self.before_write(|| format!("graphql {}", mutation_names(query).join(",")))?;
        }
        if graphql_is_repeatable(query) {
            retry_transient(
                TRANSIENT_ATTEMPTS,
                |d| self.sleep(d),
                || self.graphql_once(query, &variables),
            )
        } else {
            self.graphql_once(query, &variables)
        }
    }

    fn graphql_once(&self, query: &str, variables: &Value) -> Result<Value, BackendError> {
        retry_conflict(
            3,
            |d| self.sleep(d),
            || {
                let body = json!({"query": query, "variables": variables});
                let url = self.url("graphql")?;
                let a = self.send_limited(true, || {
                    self.request(reqwest::Method::POST, &url).json(&body)
                })?;
                parse_graphql(a.status, &a.text)
            },
        )
    }

    /// Send and read the answer. A rate limit answer ([`limit_of`]) is waited out: at most
    /// `LIMIT_WAITS` times, and only when it names at most `LIMIT_MAX_WAIT` seconds; each wait
    /// prints one line on stderr. A limit answer says that the request was not applied, so
    /// every request is sent again after the wait, also a write. Without `patient` it never
    /// waits: a rate limit answer is the error at once.
    fn send_limited(
        &self,
        patient: bool,
        build: impl Fn() -> reqwest::blocking::RequestBuilder,
    ) -> Result<Answer, BackendError> {
        let mut waits = 0;
        loop {
            let resp = build()
                .send()
                .map_err(|e| BackendError::Network(e.without_url().to_string()))?;
            let status = resp.status().as_u16();
            let headers = resp.headers().clone();
            let text = resp
                .text()
                .map_err(|e| BackendError::Network(format!("reading body: {e}")))?;
            if let Some(Limit { what, wait }) =
                limit_of(status, &headers, &text, crate::clock::now_epoch())
            {
                if patient && waits < LIMIT_WAITS && wait <= LIMIT_MAX_WAIT {
                    waits += 1;
                    // one second more: the reset time has whole seconds
                    let secs = wait + 1;
                    eprintln!(
                        "crewboard: GitHub {what} (HTTP {status}): waiting {secs} s, wait {waits} of {LIMIT_WAITS}"
                    );
                    self.sleep(Duration::from_secs(secs));
                    continue;
                }
                return Err(BackendError::rate_limited(status, wait, what));
            }
            return Ok(Answer {
                status,
                headers,
                text,
            });
        }
    }

    fn rest_inner(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        etag: Option<&str>,
    ) -> Result<Conditional, BackendError> {
        // A GET can always be repeated. A write is sent once: after a transient failure (also
        // an HTTP 500) nobody knows whether it was applied. A comment post is repeated by
        // `feed::post_comment`, which looks for the comment first.
        if method == reqwest::Method::GET {
            retry_transient(
                TRANSIENT_ATTEMPTS,
                |d| self.sleep(d),
                || self.rest_once(&method, path, body, etag, true),
            )
        } else {
            self.before_write(|| format!("{method} {}", path_only(path)))?;
            self.rest_once(&method, path, body, etag, true)
        }
    }

    fn rest_once(
        &self,
        method: &reqwest::Method,
        path: &str,
        body: Option<&Value>,
        etag: Option<&str>,
        patient: bool,
    ) -> Result<Conditional, BackendError> {
        retry_conflict(
            if patient { 3 } else { 0 },
            |d| self.sleep(d),
            || {
                let url = self.url(path)?;
                let a = self.send_limited(patient, || {
                    let mut r = self.request(method.clone(), &url);
                    if let Some(b) = body {
                        r = r.json(b);
                    }
                    if let Some(e) = etag {
                        r = r.header("If-None-Match", e);
                    }
                    r
                })?;
                let status = a.status;
                if status == 304 {
                    return Ok(Conditional::NotModified);
                }
                let etag = a
                    .headers
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let link_next = next_link(&a.headers);
                if let Some(seen) = budget_of(&a.headers)
                    && let Ok(mut g) = self.rest_budget.lock()
                {
                    *g = Some(seen);
                }
                if let Some(v) = a
                    .headers
                    .get("x-oauth-scopes")
                    .and_then(|v| v.to_str().ok())
                    && let Ok(mut g) = self.oauth_scopes.lock()
                {
                    *g = Some(v.trim().to_string());
                }
                let accepted_permissions = a
                    .headers
                    .get("x-accepted-github-permissions")
                    .and_then(|v| v.to_str().ok())
                    .map(|v| snippet(v.trim()))
                    .filter(|v| !v.is_empty());
                let text = a.text;
                if status >= 400 {
                    let message = serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
                        .unwrap_or_else(|| snippet(&text));
                    let detail = serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|v| v.get("errors").map(|e| e.to_string()))
                        .map(|e| format!(" {}", snippet(&e)))
                        .unwrap_or_default();
                    if status == 401 {
                        return Err(BackendError::Auth(message));
                    }
                    return Err(BackendError::Http {
                        status,
                        message: format!("{message}{detail}"),
                        accepted_permissions,
                    });
                }
                let body = if text.trim().is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(&text)
                        .map_err(|e| BackendError::Shape(format!("REST body is not JSON: {e}")))?
                };
                Ok(Conditional::Modified(Rest {
                    etag,
                    link_next,
                    body,
                }))
            },
        )
    }

    pub fn get(&self, path: &str) -> Result<Rest, BackendError> {
        match self.rest_inner(reqwest::Method::GET, path, None, None)? {
            Conditional::Modified(r) => Ok(r),
            Conditional::NotModified => {
                Err(BackendError::Shape("304 without If-None-Match".into()))
            }
        }
    }

    /// A GET that is sent one time: no repeat after a transient failure, no wait for a rate
    /// limit, and so no line on stderr. For a read that the caller can do without.
    pub fn get_once(&self, path: &str) -> Result<Rest, BackendError> {
        match self.rest_once(&reqwest::Method::GET, path, None, None, false)? {
            Conditional::Modified(r) => Ok(r),
            Conditional::NotModified => {
                Err(BackendError::Shape("304 without If-None-Match".into()))
            }
        }
    }

    pub fn get_conditional(
        &self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Conditional, BackendError> {
        self.rest_inner(reqwest::Method::GET, path, None, etag)
    }

    pub fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Rest, BackendError> {
        let m = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| BackendError::Shape(e.to_string()))?;
        match self.rest_inner(m, path, body, None)? {
            Conditional::Modified(r) => Ok(r),
            Conditional::NotModified => Err(BackendError::Shape("unexpected 304".into())),
        }
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Rest, BackendError> {
        self.send("POST", path, Some(body))
    }

    /// `resource` is `core` (REST) or `graphql`.
    pub fn rate_limit_of(&self, resource: &str) -> Result<RateLimit, BackendError> {
        let r = self.get("rate_limit")?;
        let core = r
            .body
            .pointer(&format!("/resources/{resource}"))
            .ok_or_else(|| {
                BackendError::Shape(format!("rate_limit has no resources.{resource}"))
            })?;
        let n = |k: &str| {
            core.get(k)
                .and_then(Value::as_u64)
                .ok_or_else(|| BackendError::Shape(format!("rate_limit core.{k} missing")))
        };
        Ok(RateLimit {
            remaining: n("remaining")?,
            limit: n("limit")?,
            reset: n("reset")? as i64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn graphql_200_with_errors_is_a_failure() {
        let body = r#"{"data":{"x":1},"errors":[{"message":"Could not resolve"}]}"#;
        let e = parse_graphql(200, body).unwrap_err();
        assert_eq!(e, BackendError::GraphQl("Could not resolve".into()));
    }

    /// The answer of GitHub to a token without `read:project`: one error per field, one type.
    fn scope_errors_body(n_fields: usize) -> String {
        let msg = "Your token has not been granted the required scopes to execute this query. \
                   The 'projectV2' field requires one of the following scopes: ['read:project'], \
                   but your token has only been granted the: ['gist', 'read:org', 'repo', \
                   'workflow'] scopes. Please modify your token's scopes at: \
                   https://github.com/settings/tokens.";
        let errs: Vec<Value> = (0..n_fields)
            .map(|_| json!({"type": "INSUFFICIENT_SCOPES", "message": msg}))
            .collect();
        json!({"data": null, "errors": errs}).to_string()
    }

    #[test]
    fn insufficient_scopes_are_one_error_with_the_scopes_and_the_fix() {
        let e = parse_graphql(200, &scope_errors_body(10)).unwrap_err();
        assert_eq!(
            e,
            BackendError::InsufficientScopes {
                needed: vec!["read:project".into()],
                granted: ["gist", "read:org", "repo", "workflow"]
                    .map(String::from)
                    .to_vec(),
                other: vec![],
            }
        );
        let text = e.to_string();
        assert_eq!(
            text,
            "the GitHub token lacks the scope read:project (it has: gist, read:org, repo, workflow). \
             For a gh login: gh auth refresh -h github.com -s project. \
             Or create a token with that scope."
        );
        assert!(!text.contains('\n') && text.len() < 250, "{text}");
        assert_eq!(
            crate::error::CbError::Network(e).exit(),
            crate::exit::Exit::Config
        );
    }

    #[test]
    fn scopes_of_several_errors_are_joined_without_duplicates() {
        let body = json!({"errors": [
            {"type": "INSUFFICIENT_SCOPES", "message":
                "x requires one of the following scopes: ['read:project', 'project'], but your token has only been granted the: ['repo'] scopes."},
            {"type": "INSUFFICIENT_SCOPES", "message":
                "y requires one of the following scopes: ['project', 'read:org'], but your token has only been granted the: ['repo'] scopes."},
        ]})
        .to_string();
        let e = parse_graphql(200, &body).unwrap_err();
        let BackendError::InsufficientScopes {
            needed, granted, ..
        } = &e
        else {
            panic!("{e:?}");
        };
        assert_eq!(needed, &["read:project", "project", "read:org"]);
        assert_eq!(granted, &["repo"]);
        assert!(e.to_string().contains("-s project,read:org."), "{e}");
    }

    #[test]
    fn a_scope_error_next_to_other_errors_keeps_the_other_messages() {
        let mut v: Value = serde_json::from_str(&scope_errors_body(3)).unwrap();
        let errs = v["errors"].as_array_mut().unwrap();
        errs.push(json!({"message": "Could not resolve"}));
        errs.push(json!({"message": "Could not resolve"}));
        let e = parse_graphql(200, &v.to_string()).unwrap_err();
        let BackendError::InsufficientScopes { other, .. } = &e else {
            panic!("{e:?}");
        };
        assert_eq!(other, &["Could not resolve"]);
        let text = e.to_string();
        assert!(text.contains("lacks the scope read:project"), "{text}");
        assert!(
            text.ends_with("Other GitHub GraphQL errors: Could not resolve"),
            "{text}"
        );
    }

    #[test]
    fn an_insufficient_scopes_error_without_a_parsable_message_stays_a_plain_error() {
        let body = r#"{"errors":[{"type":"INSUFFICIENT_SCOPES","message":"odd"}]}"#;
        assert_eq!(
            parse_graphql(200, body).unwrap_err(),
            BackendError::GraphQl("odd".into())
        );
    }

    #[test]
    fn other_graphql_errors_are_deduplicated_in_order_and_capped() {
        let msgs = ["a", "b", "a", "c", "b", "d", "e", "f", "a"];
        let errs: Vec<Value> = msgs.iter().map(|m| json!({"message": m})).collect();
        let body = json!({"errors": errs}).to_string();
        assert_eq!(
            parse_graphql(200, &body).unwrap_err(),
            BackendError::GraphQl("a; b; c; and 3 more".into())
        );
        let body = json!({"errors": [{"message": "a"}, {"message": "a"}]}).to_string();
        assert_eq!(
            parse_graphql(200, &body).unwrap_err(),
            BackendError::GraphQl("a".into())
        );
    }

    #[test]
    fn graphql_200_with_data_passes_and_warnings_are_not_errors() {
        let body = r#"{"data":{"viewer":{"login":"x"}},"extensions":{"warnings":[{"message":"deprecated"}]}}"#;
        let d = parse_graphql(200, body).unwrap();
        assert_eq!(d["viewer"]["login"], "x");
        // an empty errors array is no failure either
        assert!(parse_graphql(200, r#"{"data":{"a":1},"errors":[]}"#).is_ok());
    }

    #[test]
    fn an_html_error_body_is_named_by_its_title_and_never_printed() {
        let page = "<!DOCTYPE html>\n<html>\n  <head>\n    <meta charset=\"utf-8\">\n    <title>Unicorn! &middot; GitHub</title>\n    <style>body { color: red }</style>\n  </head>\n  <body><p>No server is currently available</p></body>\n</html>\n";
        let e = parse_graphql(504, page).unwrap_err();
        assert!(e.is_transient());
        assert_eq!(
            with_attempts(e, 3).to_string(),
            "GitHub HTTP 504: HTML page \"Unicorn! &middot; GitHub\" (after 3 attempts)"
        );
        // a page without a title, and a title over several lines
        assert_eq!(
            snippet("<html><body>bad gateway</body></html>"),
            "HTML page"
        );
        assert_eq!(
            snippet("  <HTML><HEAD><TITLE>\n 502 Bad\n Gateway </TITLE></HEAD></HTML>"),
            "HTML page \"502 Bad Gateway\""
        );
        // red proof: a JSON or a plain text body stays as it is
        assert_eq!(
            snippet("{\"message\":\"<html>\"}"),
            "{\"message\":\"<html>\"}"
        );
        assert_eq!(
            snippet("upstream <title>x</title>"),
            "upstream <title>x</title>"
        );
    }

    #[test]
    fn graphql_bad_shapes_and_statuses_are_errors() {
        assert!(matches!(
            parse_graphql(200, "<html>bad gateway</html>"),
            Err(BackendError::Shape(_))
        ));
        assert!(matches!(
            parse_graphql(200, "[]"),
            Err(BackendError::Shape(_))
        ));
        assert!(matches!(
            parse_graphql(200, r#"{"data":null}"#),
            Err(BackendError::Shape(_))
        ));
        assert!(matches!(
            parse_graphql(502, "bad gateway"),
            Err(BackendError::Http { status: 502, .. })
        ));
        assert!(matches!(
            parse_graphql(401, "{}"),
            Err(BackendError::Auth(_))
        ));
    }

    #[test]
    fn conflict_is_retried_three_times_then_fails() {
        let calls = Cell::new(0);
        let r: Result<(), _> = retry_conflict(
            3,
            |_| {},
            || {
                calls.set(calls.get() + 1);
                Err(BackendError::GraphQl(
                    "Your attempt created a temporary conflict.".into(),
                ))
            },
        );
        assert!(matches!(r, Err(BackendError::ConflictExhausted(_))));
        assert_eq!(calls.get(), 4, "1 try + 3 retries");
    }

    #[test]
    fn conflict_then_success_returns_the_success() {
        let calls = Cell::new(0);
        let waits = Cell::new(0u128);
        let r = retry_conflict(
            3,
            |d| waits.set(waits.get() + d.as_millis()),
            || {
                calls.set(calls.get() + 1);
                if calls.get() < 3 {
                    Err(BackendError::GraphQl("temporary conflict".into()))
                } else {
                    Ok(7)
                }
            },
        );
        assert_eq!(r, Ok(7));
        assert_eq!(calls.get(), 3);
        assert_eq!(waits.get(), 500 + 1000, "backoff doubles");
    }

    #[test]
    fn other_errors_are_not_retried() {
        let calls = Cell::new(0);
        let r: Result<(), _> = retry_conflict(
            3,
            |_| {},
            || {
                calls.set(calls.get() + 1);
                Err(BackendError::GraphQl("Could not resolve to a node".into()))
            },
        );
        assert!(matches!(r, Err(BackendError::GraphQl(_))));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn only_an_already_exists_422_means_reuse() {
        let dup = BackendError::Http {
            status: 422,
            message:
                r#"Validation Failed [{"resource":"Label","code":"already_exists","field":"name"}]"#
                    .into(),
            accepted_permissions: None,
        };
        assert!(is_already_exists(&dup));
        let other = BackendError::Http {
            status: 422,
            message: r#"Validation Failed [{"resource":"Label","code":"invalid","field":"color"}]"#
                .into(),
            accepted_permissions: None,
        };
        assert!(!is_already_exists(&other));
        assert!(!is_already_exists(&BackendError::Http {
            status: 404,
            message: "already_exists".into(),
            accepted_permissions: None,
        }));
    }

    #[test]
    fn the_viewer_login_is_read_from_the_user_answer() {
        assert_eq!(
            parse_viewer_login(&json!({"login": "crew-bot", "id": 1})).unwrap(),
            "crew-bot"
        );
        for bad in [
            json!({}),
            json!({"login": ""}),
            json!({"login": 3}),
            json!([]),
        ] {
            assert!(
                matches!(parse_viewer_login(&bad), Err(BackendError::Shape(_))),
                "{bad}"
            );
        }
    }

    fn net() -> BackendError {
        BackendError::Network("error sending request".into())
    }

    #[test]
    fn a_transient_error_then_success_is_one_success_after_two_attempts() {
        let calls = Cell::new(0);
        let waits = Cell::new(0u64);
        let r = retry_transient(
            3,
            |d| waits.set(waits.get() + d.as_secs()),
            || {
                calls.set(calls.get() + 1);
                if calls.get() < 2 { Err(net()) } else { Ok(5) }
            },
        );
        assert_eq!(r, Ok(5));
        assert_eq!(calls.get(), 2);
        assert_eq!(waits.get(), 2);
    }

    #[test]
    fn a_persistent_transient_error_stays_a_network_error_and_names_the_attempts() {
        let calls = Cell::new(0);
        let waits = Cell::new(0u64);
        let r: Result<(), _> = retry_transient(
            3,
            |d| waits.set(waits.get() + d.as_secs()),
            || {
                calls.set(calls.get() + 1);
                Err(net())
            },
        );
        let e = r.unwrap_err();
        assert!(
            matches!(&e, BackendError::Network(m) if m.contains("after 3 attempts")),
            "{e}"
        );
        assert_eq!(calls.get(), 3);
        assert_eq!(waits.get(), 7);
        // the exit code stays 3
        assert_eq!(
            crate::error::CbError::from(e).exit(),
            crate::exit::Exit::Network
        );
    }

    /// 500 is transient: GitHub answers 500 for faults that end by themselves (two release
    /// runs stopped on one, in a `join`). It was not transient before, because a 500 does not
    /// say whether a write was applied. That stays true, and the callers respect it: only
    /// reads and idempotent writes are repeated, and a comment post looks before it posts again.
    #[test]
    fn only_transport_errors_and_500_502_503_504_are_transient() {
        let http = |s| BackendError::Http {
            status: s,
            message: "m".into(),
            accepted_permissions: None,
        };
        for s in [500, 502, 503, 504] {
            assert!(is_transient(&http(s)), "{s}");
        }
        for s in [400, 403, 404, 422, 429, 501] {
            assert!(!is_transient(&http(s)), "{s}");
        }
        assert!(is_transient(&net()));
        for e in [
            BackendError::Auth("x".into()),
            BackendError::GraphQl("x".into()),
            BackendError::Shape("x".into()),
        ] {
            assert!(!is_transient(&e));
        }
        // a non-transient error is returned at once, after one call
        let calls = Cell::new(0);
        let r: Result<(), _> = retry_transient(
            3,
            |_| {},
            || {
                calls.set(calls.get() + 1);
                Err(http(404))
            },
        );
        assert_eq!(calls.get(), 1);
        assert!(r.is_err());
    }

    #[test]
    fn queries_and_field_value_updates_repeat_but_other_mutations_do_not() {
        assert!(graphql_is_repeatable("query{viewer{login}}"));
        assert!(graphql_is_repeatable(
            "mutation($p:ID!){updateProjectV2ItemFieldValue(input:{projectId:$p}){projectV2Item{id}}}"
        ));
        assert!(graphql_is_repeatable(
            "mutation($d:ID!){updateProjectV2DraftIssue(input:{draftIssueId:$d}){draftIssue{id}}}"
        ));
        assert!(graphql_is_repeatable(
            "mutation($p:ID!){updateProjectV2Collaborators(input:{projectId:$p}){collaborators{totalCount}}}"
        ));
        for name in [
            "createIssue",
            "addProjectV2DraftIssue",
            "createProjectV2Field",
            "updateProjectV2Field",
            "pinIssue",
            "unpinIssue",
            "deleteProjectV2Workflow",
            "createProjectV2StatusUpdate",
        ] {
            let m = format!("mutation($i:ID!){{{name}(input:{{id:$i}}){{clientMutationId}}}}");
            assert!(!graphql_is_repeatable(&m), "{name}");
            // also not next to a mutation that is repeatable
            let two = format!(
                "mutation($i:ID!){{a:updateProjectV2ItemFieldValue(input:{{itemId:$i}}){{clientMutationId}} b:{name}(input:{{id:$i}}){{clientMutationId}}}}"
            );
            assert!(!graphql_is_repeatable(&two), "{name}");
        }
        for m in [
            "mutation($p:ID!){addProjectV2DraftIssue(input:{projectId:$p}){projectItem{id}}}",
            "mutation($o:ID!){createProjectV2(input:{ownerId:$o}){projectV2{number}}}",
            "mutation($p:ID!){deleteProjectV2Item(input:{projectId:$p}){deletedItemId}}",
            "mutation{somethingNew(input:{a:1}){x}}",
            "mutation{noInputHere}",
        ] {
            assert!(!graphql_is_repeatable(m), "{m}");
        }
    }

    fn limit_headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn the_rest_budget_of_an_answer_is_read_from_its_headers_for_core_only() {
        let both = [
            ("x-ratelimit-remaining", "4321"),
            ("x-ratelimit-reset", "1700000900"),
        ];
        assert_eq!(
            budget_of(&limit_headers(&both)),
            Some((4321, 1_700_000_900))
        );
        let mut core = both.to_vec();
        core.push(("x-ratelimit-resource", "core"));
        assert_eq!(
            budget_of(&limit_headers(&core)),
            Some((4321, 1_700_000_900))
        );
        // must be ignored: another resource, one header only, a value that is no number
        let mut search = both.to_vec();
        search.push(("x-ratelimit-resource", "search"));
        assert_eq!(budget_of(&limit_headers(&search)), None);
        assert_eq!(budget_of(&limit_headers(&both[..1])), None);
        assert_eq!(budget_of(&limit_headers(&both[1..])), None);
        let bad = [
            ("x-ratelimit-remaining", "many"),
            ("x-ratelimit-reset", "1700000900"),
        ];
        assert_eq!(budget_of(&limit_headers(&bad)), None);
        assert_eq!(budget_of(&HeaderMap::new()), None);
    }

    const SECONDARY_BODY: &str = r#"{"message":"You have exceeded a secondary rate limit. Please wait a few minutes before you try again."}"#;

    #[test]
    fn a_limit_answer_names_its_wait_from_retry_after_then_the_reset_then_one_minute() {
        let now = 1_700_000_000;
        let limit = |what, wait| Some(Limit { what, wait });
        for status in [403, 429] {
            // retry-after wins over the other headers
            let h = limit_headers(&[
                ("retry-after", "7"),
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "1700000900"),
            ]);
            assert_eq!(limit_of(status, &h, "{}", now), limit("rate limit", 7));
            assert_eq!(
                limit_of(status, &h, SECONDARY_BODY, now),
                limit("secondary rate limit", 7)
            );
            // the primary limit: the seconds to the reset, at least 1, at most 3600
            for (reset, wait) in [
                ("1700000030", 30),
                ("1699999000", 1),
                ("1700999999", 3600),
                ("soon", 1),
            ] {
                let h =
                    limit_headers(&[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", reset)]);
                assert_eq!(
                    limit_of(status, &h, SECONDARY_BODY, now),
                    limit("primary rate limit", wait),
                    "{reset}"
                );
            }
            // only the message: one minute
            let h = limit_headers(&[("x-ratelimit-remaining", "57")]);
            assert_eq!(
                limit_of(status, &h, SECONDARY_BODY, now),
                limit("secondary rate limit", 60)
            );
            assert_eq!(
                limit_of(
                    status,
                    &HeaderMap::new(),
                    "You have exceeded a Secondary Rate Limit and have been temporarily blocked",
                    now
                ),
                limit("secondary rate limit", 60)
            );
            // the twin: a 403 without a header and without the words is no limit. A 429 that
            // says nothing more is one, with one minute.
            let plain = r#"{"message":"Resource not accessible by personal access token"}"#;
            let bare = (status == 429).then_some(Limit {
                what: "rate limit",
                wait: 60,
            });
            assert_eq!(limit_of(status, &h, plain, now), bare);
            // a retry-after that is no number of seconds does not count
            let h = limit_headers(&[("retry-after", "Wed, 21 Oct 2026 07:28:00 GMT")]);
            assert_eq!(limit_of(status, &h, plain, now), bare);
            // a reset time at the end of the number range does not overflow
            let h = limit_headers(&[
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "-9223372036854775808"),
            ]);
            assert_eq!(
                limit_of(status, &h, plain, i64::MAX),
                limit("primary rate limit", 1)
            );
        }
        // the error of a limit that was not waited out carries its wait
        let e = BackendError::rate_limited(403, 2400, "primary rate limit");
        assert_eq!(
            e.to_string(),
            "GitHub HTTP 403: rate limited; retry after 2400 s (primary rate limit)"
        );
        assert_eq!(e.rate_limit_wait(), Some(2400));
        assert_eq!(with_attempts(e, 3).rate_limit_wait(), Some(2400));
        assert!(!BackendError::rate_limited(429, 5, "rate limit").is_transient());
        for other in [
            BackendError::Network("rate limited; retry after 5 s".into()),
            BackendError::Http {
                status: 403,
                message: "Resource not accessible".into(),
                accepted_permissions: None,
            },
            BackendError::Http {
                status: 500,
                message: "rate limited; retry after 5 s".into(),
                accepted_permissions: None,
            },
        ] {
            assert_eq!(other.rate_limit_wait(), None, "{other}");
        }
        // another status is never a limit answer, whatever it says
        let h = limit_headers(&[("retry-after", "7"), ("x-ratelimit-remaining", "0")]);
        for status in [200, 404, 422, 500, 503] {
            assert_eq!(limit_of(status, &h, SECONDARY_BODY, now), None, "{status}");
        }
    }

    fn client_for(base: &str) -> Client {
        Client::with_base(Token::new("secret-token-xyz"), base.to_string()).unwrap()
    }

    #[test]
    fn url_follows_relative_paths_and_absolute_urls_under_the_base() {
        let c = client_for("https://api.github.com");
        assert_eq!(c.url("user").unwrap(), "https://api.github.com/user");
        assert_eq!(c.url("/user").unwrap(), "https://api.github.com/user");
        assert_eq!(
            c.url("https://api.github.com/x?page=2").unwrap(),
            "https://api.github.com/x?page=2"
        );
        let l = client_for("http://127.0.0.1:4321");
        assert_eq!(
            l.url("http://127.0.0.1:4321/x").unwrap(),
            "http://127.0.0.1:4321/x"
        );
    }

    #[test]
    fn url_refuses_an_absolute_url_outside_the_base_and_names_only_the_host() {
        let c = client_for("https://api.github.com");
        for (bad, host) in [
            ("https://evil.example/x", "evil.example"),
            (
                "https://api.github.com.evil.example/x",
                "api.github.com.evil.example",
            ),
            ("https://api.github.com@evil.example/x", "evil.example"),
            ("HTTPS://evil.example/x", "evil.example"),
            ("http://api.github.com/x", "api.github.com"),
            ("https://api.github.com", "api.github.com"),
        ] {
            let e = c.url(bad).unwrap_err().to_string();
            assert!(e.contains(host), "{bad}: {e}");
            assert!(e.contains("no request was sent"), "{bad}: {e}");
            assert!(!e.contains("secret-token-xyz"), "{e}");
        }
        let l = client_for("http://127.0.0.1:4321");
        let e = l.url("https://api.github.com/x").unwrap_err().to_string();
        assert!(e.contains("api.github.com"), "{e}");
    }

    /// A one-thread HTTP server on loopback that answers `[]` and counts connections.
    fn counting_server() -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let n = std::sync::Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut c) = conn else { continue };
                n2.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = c.read(&mut buf);
                let _ = c.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n[]",
                );
            }
        });
        (port, n)
    }

    #[test]
    fn get_follows_a_loopback_url_and_sends_no_request_for_a_foreign_one() {
        use std::sync::atomic::Ordering;
        let (port, hits) = counting_server();
        let c = client_for(&format!("http://127.0.0.1:{port}"));
        // Pass direction: an absolute URL under the base is followed.
        let r = c.get(&format!("http://127.0.0.1:{port}/x")).unwrap();
        assert_eq!(r.body, json!([]));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // Refusal direction: other absolute URLs fail and the server sees no new connection.
        for bad in [
            "https://api.github.com/x".to_string(),
            format!("https://127.0.0.1:{port}/x"),
            format!("http://127.0.0.1:{}/x", port.wrapping_add(1)),
        ] {
            let e = c.get(&bad).unwrap_err();
            assert!(matches!(e, BackendError::Shape(_)), "{bad}: {e}");
            assert!(!e.to_string().contains("secret-token-xyz"));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn api_base_accepts_loopback_http_only() {
        for ok in [
            "http://127.0.0.1:8080",
            "http://127.0.0.1",
            "http://localhost:3000/",
            "http://[::1]:9",
        ] {
            let b = parse_api_base(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
            assert!(!b.ends_with('/'), "{b}");
        }
    }

    #[test]
    fn api_base_refuses_foreign_hosts_and_tricks() {
        for bad in [
            "https://evil.example",
            "https://127.0.0.1:8080",
            "http://10.0.0.1",
            "http://localhost.evil.example",
            "http://localhost.evil.example:80",
            "http://127.0.0.1.evil.example",
            "http://evil.example/127.0.0.1",
            "http://localhost@evil.example",
            "http://127.0.0.1@evil.example",
            "http://evil.example#@localhost",
            "http://localhost:80x",
            "http://127.0.0.1:8080/path",
            "http://[::1",
            "ftp://localhost",
            "localhost:8080",
            "",
        ] {
            let e = parse_api_base(bad).unwrap_err();
            assert!(matches!(e, BackendError::Auth(_)), "{bad}");
            assert!(e.to_string().contains(API_BASE_ENV), "{e}");
        }
    }

    #[test]
    fn only_a_build_with_debug_assertions_reads_the_api_base_variable() {
        let fake = || Some("http://127.0.0.1:9/".to_string());
        let base = checked_test_base(true, fake()).unwrap();
        assert_eq!(base.as_deref(), Some("http://127.0.0.1:9"));
        // a release build ignores the variable, also a value that is refused
        assert!(checked_test_base(false, fake()).unwrap().is_none());
        let foreign = || Some("https://evil.example".to_string());
        assert!(checked_test_base(false, foreign()).unwrap().is_none());
        assert!(checked_test_base(true, foreign()).is_err());
        assert!(checked_test_base(true, Some(" ".into())).unwrap().is_none());
        assert!(checked_test_base(true, None).unwrap().is_none());
    }

    #[test]
    fn token_is_redacted_in_debug() {
        let t = Token::new("ghp_secretvalue");
        assert!(!format!("{t:?}").contains("secretvalue"));
        let c = Client::new(t).unwrap();
        assert!(!format!("{c:?}").contains("secretvalue"));
    }

    #[test]
    fn link_header_next_is_found() {
        let mut h = HeaderMap::new();
        h.insert(
            "link",
            r#"<https://api.github.com/x?page=2>; rel="next", <https://api.github.com/x?page=5>; rel="last""#
                .parse()
                .unwrap(),
        );
        assert_eq!(
            next_link(&h).as_deref(),
            Some("https://api.github.com/x?page=2")
        );
        let mut h2 = HeaderMap::new();
        h2.insert(
            "link",
            r#"<https://api.github.com/x?page=1>; rel="prev""#.parse().unwrap(),
        );
        assert_eq!(next_link(&h2), None);
    }
}
