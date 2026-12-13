//! The website's request handling: who the visitor is, the checks every
//! request passes, and which page answers.
//!
//! Every request:
//! 1. must name this site in `Host` (else 421), so the site never answers
//!    for another name pointed at the address (DNS rebinding);
//! 2. is matched against the static files first;
//! 3. has its visitor worked out from the `__Host-session` cookie (a web
//!    session, kept server-side as a hash only, crate::login_tokens);
//! 4. if `POST`: must come from this site's own pages (`Origin`, else
//!    `Sec-Fetch-Site`), carry a form body, and a valid CSRF token for the
//!    visitor's cookie (crate::web::csrf); else 403 and nothing happens.
//!
//! Pages that need a signed-in player send everyone else to the log-in page.

use super::action_limit::ActionLimit;
use super::csrf::CsrfKey;
use super::form::{cookie, Form};
use super::html::{self, page, Section, Viewer};
use super::http::{Method, Request, Response};
use super::{account, assets, friends, notifications, recovery};
use crate::accounts::{AccountStore, VerifiedAccount};
use crate::clock::WallClock;
use crate::lobby::friend_service::FriendService;
use crate::login_guard::LoginGuard;
use crate::login_tokens::{LoginToken, LoginTokenStore};
use crate::push::subscriptions::{EndpointPolicy, PushStore};
use crate::push::FriendNotifier;
use crate::random::Entropy;
use crate::recovery_codes::RecoveryCodeStore;
use crate::signups::SignupLimit;
use crate::throttle::LoginThrottle;
use std::net::IpAddr;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// The session cookie. `__Host-`: the browser takes it only over HTTPS,
/// from this host, for the whole site, so no other host (a subdomain) can
/// set or overwrite it.
pub const SESSION_COOKIE: &str = "__Host-session";
/// The cookie that binds a signed-out visitor's forms (log in, sign up).
pub const ANON_COOKIE: &str = "__Host-anon";
/// How long a web session lasts.
pub const SESSION_LIFETIME_SECS: u64 = 14 * 24 * 60 * 60;
/// Web sessions one player may have at once (browsers, devices).
pub const MAX_SESSIONS_PER_USER: usize = 8;
/// Password hashes (Argon2id, about 19 MiB each) computed at once for the
/// website; more requests wait, then get 503. Keeps a flood of log-ins from
/// exhausting memory.
const MAX_CONCURRENT_HASHES: usize = 2;
const HASH_WAIT: Duration = Duration::from_secs(5);

/// Bounds concurrent password hashing.
pub struct HashGate {
    busy: Mutex<usize>,
    freed: Condvar,
}

impl Default for HashGate {
    fn default() -> Self {
        Self { busy: Mutex::new(0), freed: Condvar::new() }
    }
}

impl HashGate {
    /// Runs `work` when a slot is free; `None` if none freed up in time.
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> Option<T> {
        {
            let busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
            let (mut busy, timeout) = self
                .freed
                .wait_timeout_while(busy, HASH_WAIT, |busy| *busy >= MAX_CONCURRENT_HASHES)
                .unwrap_or_else(|e| e.into_inner());
            if timeout.timed_out() && *busy >= MAX_CONCURRENT_HASHES {
                return None;
            }
            *busy += 1;
        }
        struct Release<'a>(&'a HashGate);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                *self.0.busy.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
                self.0.freed.notify_one();
            }
        }
        let _release = Release(self);
        Some(work())
    }
}

/// Web Push, when the server has it.
pub struct PushFeature {
    pub store: Arc<dyn PushStore>,
    pub notifier: Arc<FriendNotifier>,
    /// The VAPID public key browsers subscribe with.
    pub public_key: String,
    pub policy: EndpointPolicy,
}

/// What the website shares with the game's lobby, and its own state.
pub struct SiteServices {
    pub accounts: Arc<dyn AccountStore>,
    pub friends: FriendService,
    /// The game's login throttle: failures on the website and in the game
    /// count together, per account and per address.
    pub logins: Arc<LoginGuard>,
    /// The game's sign-up limit, shared the same way.
    pub signups: Arc<SignupLimit>,
    /// Name probes (taken names at sign-up, unknown names in friend
    /// requests), per address and per player.
    pub probes: LoginThrottle,
    /// Web sessions (hashes only).
    pub sessions: Arc<dyn LoginTokenStore>,
    /// The game's "remember me" tokens, ended with a password change.
    pub game_tokens: Arc<dyn LoginTokenStore>,
    /// Codes that reset a forgotten password (hashes only).
    pub recovery: Arc<dyn RecoveryCodeStore>,
    pub wall_clock: Arc<dyn WallClock>,
    pub push: Option<PushFeature>,
}

/// The website.
pub struct Site {
    /// `https://host[:port]`, as browsers send it in `Origin`.
    origin: String,
    /// `host[:port]`, as browsers send it in `Host`.
    host: String,
    pub(super) services: SiteServices,
    pub(super) csrf: CsrfKey,
    pub(super) hashing: HashGate,
    /// Changes each signed-in player may make (friends, notifications).
    changes: ActionLimit,
    entropy: Mutex<Box<dyn Entropy + Send>>,
}

/// The visitor of one request.
pub struct Visit {
    pub peer: IpAddr,
    pub account: Option<VerifiedAccount>,
    session: Option<LoginToken>,
    /// The cookie the CSRF token is bound to.
    binding: String,
    /// Cookies to set with the response.
    pub(super) cookies: Vec<String>,
}

impl Visit {
    pub fn viewer<'a>(&'a self, csrf: &'a str) -> Viewer<'a> {
        Viewer { name: self.account.as_ref().map(|account| account.name.as_str()), csrf }
    }
}

/// Throttle key of an address, as the game's lobby writes it.
pub fn address_key(peer: IpAddr) -> String {
    format!("addr:{peer}")
}

fn session_cookie(token: &LoginToken) -> String {
    format!(
        "{SESSION_COOKIE}={}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={SESSION_LIFETIME_SECS}",
        token.to_hex()
    )
}

fn expired_cookie(name: &str) -> String {
    format!("{name}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0")
}

fn hex_cookie(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Site {
    /// `origin` is the site's address as visitors type it:
    /// `https://burnout.example.com`, with `:port` when not 443.
    pub fn new(origin: &str, services: SiteServices, mut entropy: Box<dyn Entropy + Send>) -> Result<Self, String> {
        let host = origin
            .strip_prefix("https://")
            .filter(|host| {
                !host.is_empty()
                    && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b':')
            })
            .ok_or("the web origin must be https://HOST[:PORT], without a path")?
            .to_ascii_lowercase();
        let csrf = CsrfKey::generate(entropy.as_mut()).map_err(|e| e.to_string())?;
        Ok(Self {
            origin: format!("https://{host}"),
            host,
            services,
            csrf,
            hashing: HashGate::default(),
            changes: ActionLimit::for_website(),
            entropy: Mutex::new(entropy),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    fn random_hex(&self) -> String {
        let mut bytes = [0u8; 32];
        if self.entropy.lock().unwrap_or_else(|e| e.into_inner()).fill(&mut bytes).is_err() {
            // No randomness: a binding nobody can know, so forms fail safe.
            return "0".repeat(64);
        }
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn now(&self) -> u64 {
        self.services.wall_clock.unix_seconds()
    }

    /// Who is visiting: the session's player, or a signed-out visitor
    /// (given a binding cookie if they have none).
    fn visit(&self, request: &Request, peer: IpAddr) -> Visit {
        let cookies = request.header("cookie").unwrap_or("");
        let session = cookie(cookies, SESSION_COOKIE).and_then(|value| LoginToken::parse(value.as_bytes()));
        let account = session
            .as_ref()
            .and_then(|token| self.services.sessions.owner(token, self.now()))
            .and_then(|user| self.services.accounts.find(user));
        let mut visit = Visit { peer, account: None, session: None, binding: String::new(), cookies: Vec::new() };
        match (session, account) {
            (Some(token), Some(account)) => {
                visit.binding = format!("s:{}", token.to_hex());
                visit.session = Some(token);
                visit.account = Some(account);
            }
            (stale, _) => {
                if stale.is_some() {
                    visit.cookies.push(expired_cookie(SESSION_COOKIE));
                }
                let anon = cookie(cookies, ANON_COOKIE).filter(|value| hex_cookie(value)).map(str::to_owned);
                let anon = anon.unwrap_or_else(|| {
                    let fresh = self.random_hex();
                    visit.cookies.push(format!("{ANON_COOKIE}={fresh}; Path=/; Secure; HttpOnly; SameSite=Strict"));
                    fresh
                });
                visit.binding = format!("a:{anon}");
            }
        }
        visit
    }

    /// The CSRF token for the visitor's forms.
    pub fn csrf_token(&self, visit: &Visit) -> String {
        self.csrf.token(&visit.binding)
    }

    /// Signs `account` in: any session the visitor had ends and a new one
    /// starts (a fresh token: no session fixation).
    pub(super) fn start_session(&self, visit: &mut Visit, account: VerifiedAccount) -> Result<(), String> {
        if let Some(old) = visit.session.take() {
            self.services.sessions.redeem(&old, self.now());
        }
        let token = self.services.sessions.issue(account.id, self.now()).map_err(|e| e.to_string())?;
        visit.cookies.retain(|c| !c.starts_with(SESSION_COOKIE) && !c.starts_with(ANON_COOKIE));
        visit.cookies.push(session_cookie(&token));
        visit.cookies.push(expired_cookie(ANON_COOKIE));
        visit.binding = format!("s:{}", token.to_hex());
        visit.session = Some(token);
        visit.account = Some(account);
        Ok(())
    }

    /// Signs the visitor out of this browser.
    pub(super) fn end_session(&self, visit: &mut Visit) {
        if let Some(token) = visit.session.take() {
            self.services.sessions.redeem(&token, self.now());
        }
        visit.account = None;
        visit.cookies.push(expired_cookie(SESSION_COOKIE));
    }

    /// Whether a POST comes from this site's own pages. Browsers send
    /// `Origin` with every POST; `Sec-Fetch-Site` is the fallback. A request
    /// with neither (not a browser) still needs the CSRF token.
    fn same_origin(&self, request: &Request) -> bool {
        if request.header_count("origin") > 1 {
            return false;
        }
        match (request.header("origin"), request.header("sec-fetch-site")) {
            (Some(origin), _) => origin.eq_ignore_ascii_case(&self.origin),
            (None, Some(site)) => site == "same-origin",
            (None, None) => true,
        }
    }

    fn host_ok(&self, request: &Request) -> bool {
        request.header("host").is_some_and(|host| {
            let host = host.to_ascii_lowercase();
            host == self.host || host.strip_suffix(":443").is_some_and(|bare| bare == self.host)
        })
    }

    /// A page for a refused or failed request.
    pub(super) fn message_page(&self, visit: &Visit, status: u16, title: &str, text: &str) -> Response {
        let csrf = self.csrf_token(visit);
        let main = format!(
            r#"<section class="card narrow"><h1>{}</h1><p>{}</p><p><a class="button" href="/">Home</a></p></section>"#,
            html::esc(title),
            html::esc(text)
        );
        Response::html(status, page(title, Section::Home, &visit.viewer(&csrf), &main))
    }

    /// Answers one request.
    pub fn handle(&self, request: &Request, peer: IpAddr) -> Response {
        if !self.host_ok(request) {
            return Response::text(421, "This server answers only for its own name.\n");
        }
        if matches!(request.method, Method::Get | Method::Head) {
            if let Some(asset) = assets::lookup(&request.path) {
                return asset;
            }
        }
        let mut visit = self.visit(request, peer);
        let mut response = self.route(request, &mut visit);
        for cookie in visit.cookies.drain(..) {
            response.set_header("set-cookie", &cookie);
        }
        response
    }

    fn route(&self, request: &Request, visit: &mut Visit) -> Response {
        let form = match request.method {
            Method::Post => match self.check_post(request, visit) {
                Ok(form) => form,
                Err(response) => return response,
            },
            Method::Get | Method::Head => Form::default(),
        };
        let get = matches!(request.method, Method::Get | Method::Head);
        let path = request.path.as_str();
        let signed_in = visit.account.is_some();
        if !get && Self::is_change(path) {
            if let Some(account) = &visit.account {
                if !self.changes.take(account.id, std::time::Instant::now()) {
                    eprintln!("[web] security: {} (user {}) is changing too fast", visit.peer, account.id);
                    return self.message_page(
                        visit,
                        429,
                        "Slow down",
                        "That was a lot of changes in a short time. Wait a minute and try again.",
                    );
                }
            }
        }
        match (get, path) {
            (true, "/") => home(self, visit),
            (true, "/signup") if signed_in => Response::see_other("/friends"),
            (true, "/login") if signed_in => Response::see_other("/friends"),
            (true, "/forgot") if signed_in => Response::see_other("/account"),
            (true, "/signup") => account::signup_page(self, visit, None, ""),
            (false, "/signup") => account::signup(self, visit, &form),
            (true, "/login") => account::login_page(self, visit, request.query_code("m"), None, ""),
            (false, "/login") => account::login(self, visit, &form),
            (true, "/forgot") => recovery::forgot_page(self, visit, None, ""),
            (false, "/forgot") => recovery::forgot(self, visit, &form),
            (false, "/logout") => {
                self.end_session(visit);
                Response::see_other("/login?m=logged-out")
            }
            (_, "/account" | "/account/password" | "/account/recovery" | "/account/everywhere")
            | (
                _,
                "/friends" | "/friends/add" | "/friends/accept" | "/friends/remove" | "/friends/block"
                | "/friends/unblock",
            )
            | (
                _,
                "/notifications"
                | "/notifications/settings"
                | "/notifications/subscribe"
                | "/notifications/unsubscribe",
            )
            | (_, "/notifications/test" | "/notifications/forget")
                if !signed_in =>
            {
                if get {
                    Response::see_other("/login?m=sign-in-first")
                } else {
                    self.message_page(visit, 403, "Signed out", "Log in again, then try once more.")
                }
            }
            (true, "/account") => account::account_page(self, visit, request.query_code("m"), None),
            (false, "/account/password") => account::change_password(self, visit, &form),
            (false, "/account/recovery") => recovery::new_code(self, visit, &form),
            (false, "/account/everywhere") => account::log_out_everywhere(self, visit),
            (true, "/friends") => friends::friends_page(self, visit, request.query_code("m"), request.query_code("n")),
            (false, "/friends/add") => friends::add(self, visit, &form),
            (false, "/friends/accept" | "/friends/remove" | "/friends/block" | "/friends/unblock") => {
                friends::change(self, visit, path, &form)
            }
            (true, "/notifications") => notifications::page(self, visit, request.query_code("m")),
            (false, "/notifications/settings") => notifications::settings(self, visit, &form),
            (false, "/notifications/subscribe") => notifications::subscribe(self, visit, &form),
            (false, "/notifications/unsubscribe") => notifications::unsubscribe(self, visit, &form),
            (false, "/notifications/test") => notifications::test(self, visit),
            (false, "/notifications/forget") => notifications::forget(self, visit),
            (_, "/" | "/logout" | "/account" | "/friends" | "/notifications") => self
                .message_page(visit, 405, "Not allowed", "That page does not take this kind of request.")
                .with_header("allow", if path == "/logout" { "POST" } else { "GET, HEAD" }),
            _ => self.message_page(visit, 404, "Wrong turn", "There is no page here. Head back to the main road."),
        }
    }

    /// Forms that rewrite a player's saved friends or notification settings.
    fn is_change(path: &str) -> bool {
        path.starts_with("/friends/") || path.starts_with("/notifications/")
    }

    /// The checks every POST passes before any page sees it.
    fn check_post(&self, request: &Request, visit: &Visit) -> Result<Form, Response> {
        let refused = |why: &str| {
            eprintln!("[web] security: POST {} from {} refused: {why}", request.path, visit.peer);
            Err(self.message_page(
                visit,
                403,
                "Form expired",
                "This form was out of date. Reload the page and try again.",
            ))
        };
        if !self.same_origin(request) {
            return refused("cross-origin");
        }
        let form_type = request.header("content-type").is_some_and(|value| {
            value.split(';').next().is_some_and(|t| t.trim().eq_ignore_ascii_case("application/x-www-form-urlencoded"))
        });
        if !form_type {
            return refused("not a form");
        }
        let Ok(form) = Form::parse(&request.body) else {
            return refused("malformed form");
        };
        match form.get("csrf") {
            Some(token) if self.csrf.verify(&visit.binding, token) => Ok(form),
            _ => refused("bad CSRF token"),
        }
    }
}

fn home(site: &Site, visit: &Visit) -> Response {
    let csrf = site.csrf_token(visit);
    let actions = match &visit.account {
        Some(account) => format!(
            r#"<p class="lead">Welcome back, <strong>{}</strong>.</p><p class="actions"><a class="button" href="/friends">Friends</a><a class="button secondary" href="/notifications">Notifications</a></p>"#,
            html::esc(account.name.as_str())
        ),
        None => r#"<p class="actions"><a class="button" href="/signup">Sign up</a><a class="button secondary" href="/login">Log in</a></p>"#.to_owned(),
    };
    let main = format!(
        r#"<section class="hero">
<h1>Paradise City is <em>back online</em></h1>
<img class="skyline" src="/skyline.svg" alt="" width="1200" height="320">
<p class="lead">One account for the game and this site. Manage your friends list from anywhere, and get a notification on your phone or computer the moment a friend starts playing.</p>
{actions}
</section>
<section class="features">
<div class="card"><h2>One account</h2><p>Sign up here or in the game's own Online menu, then use the same name and password in both.</p></div>
<div class="card"><h2>Friends</h2><p>Send, accept and remove friend requests. Changes show up in the in-game Friends menu straight away.</p></div>
<div class="card"><h2>Notifications</h2><p>Turn on notifications and hear when a friend signs in to Paradise City. Works on iPhone and iPad from the Home Screen.</p></div>
</section>"#
    );
    Response::html(200, page("Home", Section::Home, &visit.viewer(&csrf), &main))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_gate_caps_concurrency() {
        let gate = Arc::new(HashGate::default());
        let peak = Arc::new(Mutex::new((0usize, 0usize)));
        let threads: Vec<_> = (0..6)
            .map(|_| {
                let (gate, peak) = (Arc::clone(&gate), Arc::clone(&peak));
                std::thread::spawn(move || {
                    gate.run(|| {
                        {
                            let mut p = peak.lock().unwrap();
                            p.0 += 1;
                            p.1 = p.1.max(p.0);
                        }
                        std::thread::sleep(Duration::from_millis(20));
                        peak.lock().unwrap().0 -= 1;
                    })
                })
            })
            .collect();
        for thread in threads {
            assert!(thread.join().unwrap().is_some());
        }
        assert_eq!(peak.lock().unwrap().1, MAX_CONCURRENT_HASHES);
    }
}
