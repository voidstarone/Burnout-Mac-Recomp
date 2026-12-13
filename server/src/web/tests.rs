//! The website end to end, through `Site::handle`, with in-memory stores:
//! cookies, CSRF, sign-up, log-in, throttling, friends shared with the
//! game's friend service, password change and notification settings.

use super::http::{parse_request, Parsed, Request, Response};
use super::site::{PushFeature, Site, SiteServices, ANON_COOKIE, SESSION_COOKIE};
use crate::accounts::{AccountName, AccountStore, MemoryAccounts};
use crate::clock::{SystemClock, WallClock};
use crate::friends::MemoryFriends;
use crate::lobby::friend_activity::FriendActivity;
use crate::lobby::friend_service::FriendService;
use crate::lobby::mailboxes::Mailboxes;
use crate::lobby::password::Password;
use crate::login_guard::LoginGuard;
use crate::login_tokens::{LoginTokenStore, MemoryLoginTokens};
use crate::push::sender::tests::sender;
use crate::push::subscriptions::tests::{AUTH, P256DH};
use crate::push::subscriptions::{EndpointPolicy, MemoryPushStore, PushStore};
use crate::push::FriendNotifier;
use crate::random::OsEntropy;
use crate::recovery_codes::{MemoryRecoveryCodes, RecoveryCodeStore};
use crate::signups::{SignupLimit, SignupPolicy};
use crate::throttle::{LoginThrottle, ThrottlePolicy};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

const ORIGIN: &str = "https://burnout.example.com";
const HOST: &str = "burnout.example.com";

struct Clock;

impl WallClock for Clock {
    fn unix_seconds(&self) -> u64 {
        1_800_000_000
    }
}

struct World {
    site: Site,
    accounts: Arc<dyn AccountStore>,
    friends: FriendService,
    game_tokens: Arc<dyn LoginTokenStore>,
    push: Arc<dyn PushStore>,
    recovery: Arc<dyn RecoveryCodeStore>,
}

fn world() -> World {
    let accounts: Arc<dyn AccountStore> = Arc::new(MemoryAccounts::new(OsEntropy));
    let friends = FriendService::new(
        Arc::clone(&accounts),
        Arc::new(MemoryFriends::default()),
        Arc::new(FriendActivity::default()),
        Arc::new(Mailboxes::default()),
    );
    let game_tokens: Arc<dyn LoginTokenStore> = Arc::new(MemoryLoginTokens::new(OsEntropy));
    let push: Arc<dyn PushStore> = Arc::new(MemoryPushStore::default());
    let recovery: Arc<dyn RecoveryCodeStore> = Arc::new(MemoryRecoveryCodes::new(OsEntropy));
    let (notifier, _worker) =
        FriendNotifier::spawn(Arc::clone(&push), sender(201).0, SystemClock, Arc::new(|_: &str| {}));
    let services = SiteServices {
        accounts: Arc::clone(&accounts),
        friends: friends.clone(),
        logins: Arc::new(LoginGuard::new(
            ThrottlePolicy { base_lockout: std::time::Duration::from_secs(60), ..Default::default() },
            ThrottlePolicy { free_failures: 8, base_lockout: std::time::Duration::from_secs(60), ..Default::default() },
            SystemClock,
        )),
        signups: Arc::new(SignupLimit::new(SignupPolicy { per_address: 3, ..Default::default() }, SystemClock)),
        probes: LoginThrottle::new(ThrottlePolicy { free_failures: 3, ..Default::default() }, SystemClock),
        sessions: Arc::new(MemoryLoginTokens::new(OsEntropy).with_limits(3600, 4)),
        game_tokens: Arc::clone(&game_tokens),
        recovery: Arc::clone(&recovery),
        wall_clock: Arc::new(Clock),
        push: Some(PushFeature {
            store: Arc::clone(&push),
            notifier,
            public_key: "BPUBLICKEY".into(),
            policy: EndpointPolicy::public(),
        }),
    };
    let site = Site::new(ORIGIN, services, Box::new(OsEntropy)).unwrap();
    World { site, accounts, friends, game_tokens, push, recovery }
}

/// A browser: keeps cookies, reads the CSRF token from the last page.
struct Browser<'a> {
    world: &'a World,
    peer: IpAddr,
    cookies: Vec<(String, String)>,
    csrf: String,
}

fn request(text: &str) -> Request {
    match parse_request(text.as_bytes()) {
        Ok(Parsed::Complete(request, _)) => request,
        other => panic!("{other:?}"),
    }
}

impl<'a> Browser<'a> {
    fn new(world: &'a World, last: u8) -> Self {
        Self { world, peer: IpAddr::V4(Ipv4Addr::new(198, 51, 100, last)), cookies: Vec::new(), csrf: String::new() }
    }

    fn cookie_header(&self) -> String {
        self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
    }

    fn take(&mut self, response: Response) -> Response {
        let mut cookies: Vec<String> = Vec::new();
        let mut out = Vec::new();
        response.write_to(&mut out, false, true).unwrap();
        for line in String::from_utf8_lossy(&out).lines() {
            if let Some(value) = line.strip_prefix("set-cookie: ") {
                cookies.push(value.to_owned());
            }
        }
        for cookie in cookies {
            assert!(
                cookie.contains("Secure") && cookie.contains("HttpOnly") && cookie.contains("SameSite"),
                "{cookie}"
            );
            let (pair, _) = cookie.split_once(';').unwrap();
            let (name, value) = pair.split_once('=').unwrap();
            self.cookies.retain(|(n, _)| n != name);
            if !value.is_empty() && !cookie.contains("Max-Age=0") {
                self.cookies.push((name.to_owned(), value.to_owned()));
            }
        }
        let body = String::from_utf8_lossy(&response.body);
        if let Some(at) = body.find(r#"name="csrf" value=""#) {
            let rest = &body[at + 19..];
            self.csrf = rest[..rest.find('"').unwrap()].to_owned();
        }
        response
    }

    fn get(&mut self, path: &str) -> Response {
        let text = format!("GET {path} HTTP/1.1\r\nHost: {HOST}\r\nCookie: {}\r\n\r\n", self.cookie_header());
        let response = self.world.site.handle(&request(&text), self.peer);
        self.take(response)
    }

    fn post_raw(&mut self, path: &str, body: &str, extra: &str) -> Response {
        let text = format!(
            "POST {path} HTTP/1.1\r\nHost: {HOST}\r\nCookie: {}\r\nContent-Type: application/x-www-form-urlencoded\r\n{extra}Content-Length: {}\r\n\r\n{body}",
            self.cookie_header(),
            body.len()
        );
        let response = self.world.site.handle(&request(&text), self.peer);
        self.take(response)
    }

    fn post(&mut self, path: &str, fields: &[(&str, &str)]) -> Response {
        let mut body = form_urlencoded::Serializer::new(String::new());
        body.append_pair("csrf", &self.csrf.clone());
        for (name, value) in fields {
            body.append_pair(name, value);
        }
        self.post_raw(path, &body.finish(), &format!("Origin: {ORIGIN}\r\n"))
    }

    fn signup(&mut self, name: &str, password: &str) -> Response {
        self.get("/signup");
        self.post("/signup", &[("name", name), ("password", password), ("confirm", password)])
    }

    fn login(&mut self, name: &str, password: &str) -> Response {
        self.get("/login");
        self.post("/login", &[("name", name), ("password", password)])
    }

    fn has_session(&self) -> bool {
        self.cookies.iter().any(|(n, _)| n == SESSION_COOKIE)
    }
}

fn body(response: &Response) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

fn location(response: &Response) -> &str {
    response.header("location").unwrap_or("")
}

/// The recovery code a page shows, if it shows one.
fn recovery_code(response: &Response) -> Option<String> {
    let page = body(response);
    let start = page.find(r#"class="recovery-code">"#)? + 22;
    Some(page[start..start + page[start..].find('<')?].to_owned())
}

fn forgot(browser: &mut Browser, name: &str, code: &str, password: &str) -> Response {
    browser.get("/forgot");
    browser.post("/forgot", &[("name", name), ("code", code), ("password", password), ("confirm", password)])
}

#[test]
fn a_recovery_code_resets_a_forgotten_password() {
    let world = world();
    let mut phone = Browser::new(&world, 40);
    let code = recovery_code(&phone.signup("Racer", "takedown99")).unwrap();
    let id = world.accounts.find_by_name(&AccountName::parse(b"Racer").unwrap()).unwrap().id;
    let game_token = world.game_tokens.issue(id, 1_800_000_000).unwrap();

    let mut stranger = Browser::new(&world, 41);
    assert!(body(&stranger.get("/login")).contains(r#"href="/forgot""#), "the log-in page links to it");
    let wrong = forgot(&mut stranger, "Racer", "AAAA-AAAA-AAAA-AAAA-AAAA", "newpass123");
    let unknown = forgot(&mut stranger, "Nobody", &code, "newpass123");
    assert_eq!((wrong.status, unknown.status), (401, 401));
    let strip = |r: &Response| body(r).replace("Racer", "").replace("Nobody", "");
    let without_csrf = |s: &str| s.lines().filter(|l| !l.contains("csrf")).collect::<Vec<_>>().join("\n");
    assert_eq!(without_csrf(&strip(&wrong)), without_csrf(&strip(&unknown)), "no difference for an unknown name");
    assert!(!stranger.has_session());

    let mut laptop = Browser::new(&world, 42);
    let typed = code.to_lowercase().replace('-', " ");
    let reset = forgot(&mut laptop, "racer", &typed, "newpass123");
    assert_eq!(reset.status, 200);
    let new_code = recovery_code(&reset).expect("a new code is shown");
    assert_ne!(new_code, code);
    assert!(laptop.has_session(), "the reset signs this browser in");
    assert_eq!(phone.get("/account").status, 303, "other browsers are signed out");
    assert_eq!(world.game_tokens.owner(&game_token, 1_800_000_001), None, "the game's saved log-in ends");
    let name = AccountName::parse(b"Racer").unwrap();
    assert!(world.accounts.verify(&name, &Password::new(b"newpass123").unwrap()).is_some());
    assert_eq!(forgot(&mut Browser::new(&world, 43), "Racer", &code, "again12345").status, 401, "a code works once");
    assert_eq!(laptop.get("/forgot").status, 303, "signed-in players go to their account page");
}

#[test]
fn wrong_recovery_codes_count_with_wrong_passwords() {
    let world = world();
    let code = recovery_code(&Browser::new(&world, 44).signup("Racer", "takedown99")).unwrap();
    let mut browser = Browser::new(&world, 45);
    for _ in 0..3 {
        browser.login("Racer", "nottheone");
    }
    for _ in 0..3 {
        forgot(&mut browser, "Racer", "AAAA-AAAA-AAAA-AAAA-AAAA", "newpass123");
    }
    assert_eq!(forgot(&mut browser, "Racer", &code, "newpass123").status, 429, "the address is locked out");
    let name = AccountName::parse(b"Racer").unwrap();
    assert!(world.accounts.verify(&name, &Password::new(b"takedown99").unwrap()).is_some(), "nothing changed");
}

#[test]
fn the_account_page_makes_a_new_recovery_code() {
    let world = world();
    let name = AccountName::parse(b"OldTimer").unwrap();
    let id = world.accounts.create(&name, &Password::new(b"takedown99").unwrap()).unwrap();
    let mut browser = Browser::new(&world, 46);
    browser.login("OldTimer", "takedown99");
    assert!(body(&browser.get("/account")).contains("no recovery code"), "an account from before recovery codes");
    let wrong = browser.post("/account/recovery", &[("current", "nottheone")]);
    assert!(body(&wrong).contains("current password is wrong"));
    assert!(!world.recovery.has_code(id));
    let first = recovery_code(&browser.post("/account/recovery", &[("current", "takedown99")])).unwrap();
    assert!(!body(&browser.get("/account")).contains("no recovery code"));
    let second = recovery_code(&browser.post("/account/recovery", &[("current", "takedown99")])).unwrap();
    assert_eq!(forgot(&mut Browser::new(&world, 47), "OldTimer", &first, "newpass123").status, 401, "replaced");
    assert_eq!(forgot(&mut Browser::new(&world, 48), "OldTimer", &second, "newpass123").status, 200);
    assert_eq!(Browser::new(&world, 49).post("/account/recovery", &[("current", "newpass123")]).status, 403);
}

#[test]
fn forms_from_before_log_in_are_refused_after_it() {
    // The session rotates at log-in, and with it the CSRF binding.
    let world = world();
    let mut browser = Browser::new(&world, 20);
    browser.get("/signup");
    let before = browser.csrf.clone();
    browser.post("/signup", &[("name", "Racer"), ("password", "takedown99"), ("confirm", "takedown99")]);
    browser.csrf = before;
    assert_eq!(browser.post("/friends/add", &[("name", "Other")]).status, 403);
    browser.get("/friends");
    assert_eq!(browser.post("/friends/add", &[("name", "Other")]).status, 303);
}

#[test]
fn signup_logs_in_and_the_account_works_in_the_game() {
    let world = world();
    let mut browser = Browser::new(&world, 1);
    let response = browser.signup("Racer", "takedown99");
    assert_eq!(response.status, 200, "the recovery code page");
    assert!(recovery_code(&response).is_some());
    assert!(body(&response).contains(r#"href="/friends?m=welcome""#));
    assert!(browser.has_session());
    assert!(!browser.cookies.iter().any(|(n, _)| n == ANON_COOKIE), "the anonymous cookie is dropped");
    assert!(body(&browser.get("/friends")).contains("Welcome") || browser.get("/friends").status == 200);
    let name = AccountName::parse(b"racer").unwrap();
    assert!(
        world.accounts.verify(&name, &Password::new(b"takedown99").unwrap()).is_some(),
        "the game's account store has it"
    );
}

#[test]
fn signup_rules() {
    let world = world();
    let mut browser = Browser::new(&world, 2);
    assert_eq!(browser.signup("ab", "takedown99").status, 422);
    assert_eq!(browser.signup("admin", "takedown99").status, 422);
    assert_eq!(browser.signup("Racer", "short").status, 422);
    assert_eq!(browser.signup("Racer", "racer").status, 422);
    browser.get("/signup");
    let mismatch = browser.post("/signup", &[("name", "Racer"), ("password", "takedown99"), ("confirm", "takedown98")]);
    assert_eq!(mismatch.status, 422);
    assert_eq!(browser.signup("Racer", "takedown99").status, 200);
    let mut other = Browser::new(&world, 3);
    let taken = other.signup("RACER", "takedown99");
    assert_eq!(taken.status, 409);
    assert!(body(&taken).contains("taken"));
}

#[test]
fn signups_per_address_are_capped() {
    let world = world();
    for i in 0..3 {
        assert_eq!(Browser::new(&world, 4).signup(&format!("Racer{i}"), "takedown99").status, 200);
    }
    assert_eq!(Browser::new(&world, 4).signup("Racer9", "takedown99").status, 429);
}

#[test]
fn wrong_logins_look_alike_and_are_throttled() {
    let world = world();
    Browser::new(&world, 5).signup("Racer", "takedown99");
    let mut browser = Browser::new(&world, 6);
    let wrong_password = browser.login("Racer", "nottheone");
    let no_account = browser.login("Nobody", "nottheone");
    assert_eq!(wrong_password.status, 401);
    assert_eq!(no_account.status, 401);
    let strip = |r: &Response| body(r).replace("Racer", "").replace("Nobody", "");
    let (a, b) = (strip(&wrong_password), strip(&no_account));
    let without_csrf = |s: &str| s.lines().filter(|l| !l.contains("csrf")).collect::<Vec<_>>().join("\n");
    assert_eq!(without_csrf(&a), without_csrf(&b), "no difference between a wrong password and an unknown name");
    for _ in 0..5 {
        browser.login("Nobody", "nottheone");
    }
    let locked = browser.login("Racer", "takedown99");
    assert_eq!(locked.status, 429, "the right password is refused while the address is locked out");
    assert!(!browser.has_session());
    // One address alone cannot keep the player out.
    assert_eq!(Browser::new(&world, 7).login("Racer", "takedown99").status, 303, "another address gets in");
    // Guesses at one account from many addresses lock the account for new
    // addresses, but not where the player has logged in before.
    for last in 30..38 {
        Browser::new(&world, last).login("Racer", "nottheone");
    }
    assert_eq!(Browser::new(&world, 8).login("Racer", "takedown99").status, 429, "the account count is shared");
    assert_eq!(Browser::new(&world, 7).login("Racer", "takedown99").status, 303, "a known address still gets in");
    assert_eq!(Browser::new(&world, 5).login("Racer", "takedown99").status, 303, "so does the sign-up address");
}

#[test]
fn posts_need_the_token_the_origin_and_a_form() {
    let world = world();
    let mut browser = Browser::new(&world, 8);
    browser.signup("Racer", "takedown99");
    browser.get("/friends");
    let good_csrf = browser.csrf.clone();
    browser.csrf = "0".repeat(64);
    assert_eq!(browser.post("/friends/add", &[("name", "Other")]).status, 403, "bad token");
    browser.csrf = good_csrf.clone();
    let body = format!("csrf={good_csrf}&name=Other");
    assert_eq!(browser.post_raw("/friends/add", &body, "Origin: https://evil.example\r\n").status, 403, "cross-origin");
    assert_eq!(browser.post_raw("/friends/add", &body, "Sec-Fetch-Site: cross-site\r\n").status, 403, "cross-site");
    assert_eq!(browser.post_raw("/friends/add", &body, &format!("Origin: {ORIGIN}\r\n")).status, 303, "same origin");
    let mut stranger = Browser::new(&world, 9);
    stranger.get("/login");
    stranger.csrf = good_csrf;
    assert_eq!(
        stranger.post("/login", &[("name", "Racer"), ("password", "takedown99")]).status,
        403,
        "token of another visitor"
    );
    let json = format!(
        "POST /logout HTTP/1.1\r\nHost: {HOST}\r\nCookie: {}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
        browser.cookie_header()
    );
    assert_eq!(world.site.handle(&request(&json), browser.peer).status, 403, "not a form");
}

#[test]
fn other_host_names_are_refused() {
    let world = world();
    let response =
        world.site.handle(&request("GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n"), IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(response.status, 421);
    let ok = world
        .site
        .handle(&request(&format!("GET / HTTP/1.1\r\nHost: {HOST}:443\r\n\r\n")), IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(ok.status, 200);
}

#[test]
fn pages_need_a_session_and_logout_ends_it() {
    let world = world();
    let mut browser = Browser::new(&world, 10);
    for path in ["/friends", "/account", "/notifications"] {
        let response = browser.get(path);
        assert_eq!((response.status, location(&response)), (303, "/login?m=sign-in-first"), "{path}");
    }
    browser.signup("Racer", "takedown99");
    let session = browser.cookies.clone();
    assert_eq!(browser.get("/account").status, 200);
    assert_eq!(location(&browser.post("/logout", &[])), "/login?m=logged-out");
    assert!(!browser.has_session());
    browser.cookies = session;
    assert_eq!(browser.get("/account").status, 303, "the old cookie no longer works");
}

#[test]
fn login_rotates_the_session() {
    let world = world();
    let mut browser = Browser::new(&world, 11);
    browser.signup("Racer", "takedown99");
    let first = browser.cookies.clone();
    browser.post("/logout", &[]);
    browser.login("Racer", "takedown99");
    assert!(browser.has_session());
    assert_ne!(first, browser.cookies);
    // A planted session cookie is replaced at log-in, never adopted.
    let mut planted = Browser::new(&world, 12);
    planted.cookies.push((SESSION_COOKIE.into(), "ab".repeat(32)));
    planted.login("Racer", "takedown99");
    assert!(planted.cookies.iter().all(|(_, v)| *v != "ab".repeat(32)));
}

#[test]
fn friends_on_the_site_are_the_games_friends() {
    let world = world();
    let mut alpha = Browser::new(&world, 13);
    alpha.signup("Alpha", "takedown99");
    let mut bravo = Browser::new(&world, 14);
    bravo.signup("Bravo", "takedown99");
    let alpha_id = world.accounts.find_by_name(&AccountName::parse(b"Alpha").unwrap()).unwrap().id;
    let bravo_id = world.accounts.find_by_name(&AccountName::parse(b"Bravo").unwrap()).unwrap().id;

    alpha.get("/friends");
    let sent = alpha.post("/friends/add", &[("name", "bravo")]);
    let unknown = alpha.post("/friends/add", &[("name", "Charlie")]);
    assert_eq!(location(&sent), location(&unknown), "the same answer for a name that does not exist");
    assert!(world.friends.overview(bravo_id)[0].standing.request_received, "the game sees the request");

    let page = body(&bravo.get("/friends"));
    assert!(page.contains("Requests for you") && page.contains("Alpha"));
    bravo.post("/friends/accept", &[("name", "Alpha")]);
    assert!(world.friends.overview(alpha_id)[0].standing.friends);

    // A change made in the game shows on the site.
    world.friends.remove(alpha_id, bravo_id).unwrap();
    assert!(!body(&bravo.get("/friends")).contains("Alpha"));

    // Only players on one's own list can be changed.
    assert_eq!(location(&bravo.post("/friends/block", &[("name", "Alpha")])), "/friends?m=unchanged");
    alpha.post("/friends/add", &[("name", "Bravo")]);
    bravo.get("/friends");
    bravo.post("/friends/block", &[("name", "Alpha")]);
    let seen = world.friends.overview(alpha_id);
    assert_eq!(seen.len(), 1);
    assert!(seen[0].standing.request_sent && !seen[0].standing.blocked_by, "a block looks like an unanswered request");
    assert!(!body(&bravo.get("/friends")).contains("Requests for you"), "the blocker never sees it");
    // Asking again after a block reads like any other request.
    world.friends.remove(alpha_id, bravo_id).unwrap();
    alpha.get("/friends");
    assert_eq!(location(&alpha.post("/friends/add", &[("name", "Bravo")])), "/friends?m=requested");
    assert!(body(&alpha.get("/friends")).contains("Waiting for an answer"));
}

#[test]
fn unknown_friend_names_are_throttled() {
    let world = world();
    let mut browser = Browser::new(&world, 15);
    browser.signup("Racer", "takedown99");
    browser.get("/friends");
    for i in 0..3 {
        browser.post("/friends/add", &[("name", &format!("Ghost{i}"))]);
    }
    assert_eq!(location(&browser.post("/friends/add", &[("name", "Ghost9")])), "/friends?m=slow-down");
}

#[test]
fn password_change_ends_other_sessions_and_game_tokens() {
    let world = world();
    let mut phone = Browser::new(&world, 16);
    phone.signup("Racer", "takedown99");
    let mut laptop = Browser::new(&world, 17);
    laptop.login("Racer", "takedown99");
    let id = world.accounts.find_by_name(&AccountName::parse(b"Racer").unwrap()).unwrap().id;
    let game_token = world.game_tokens.issue(id, 1_800_000_000).unwrap();
    laptop.get("/notifications");
    laptop.post(
        "/notifications/subscribe",
        &[("endpoint", "https://fcm.googleapis.com/fcm/send/laptop"), ("p256dh", P256DH), ("auth", AUTH)],
    );
    assert_eq!(world.push.subscriptions(id).len(), 1);

    phone.get("/account");
    let wrong = phone
        .post("/account/password", &[("current", "nope-nope"), ("password", "newpass123"), ("confirm", "newpass123")]);
    assert!(body(&wrong).contains("current password is wrong"));
    let changed = phone
        .post("/account/password", &[("current", "takedown99"), ("password", "newpass123"), ("confirm", "newpass123")]);
    assert_eq!(location(&changed), "/account?m=password-changed");
    assert_eq!(phone.get("/account").status, 200, "this browser stays signed in, with a new session");
    assert_eq!(laptop.get("/account").status, 303, "the other browser is signed out");
    assert_eq!(world.game_tokens.owner(&game_token, 1_800_000_001), None, "the game's saved log-in ends");
    assert!(world.push.subscriptions(id).is_empty(), "devices registered by any session stop getting notifications");
    let name = AccountName::parse(b"Racer").unwrap();
    assert!(world.accounts.verify(&name, &Password::new(b"newpass123").unwrap()).is_some());
}

#[test]
fn notification_settings_and_subscriptions() {
    let world = world();
    let mut browser = Browser::new(&world, 18);
    browser.signup("Racer", "takedown99");
    let id = world.accounts.find_by_name(&AccountName::parse(b"Racer").unwrap()).unwrap().id;
    let page = body(&browser.get("/notifications"));
    assert!(page.contains(r#"data-key="BPUBLICKEY""#));
    let endpoint = "https://fcm.googleapis.com/fcm/send/abc";
    let refused = browser
        .post("/notifications/subscribe", &[("endpoint", "http://10.1.2.3/x"), ("p256dh", P256DH), ("auth", AUTH)]);
    assert_eq!(refused.status, 422, "no requests into private networks");
    let saved = browser.post("/notifications/subscribe", &[("endpoint", endpoint), ("p256dh", P256DH), ("auth", AUTH)]);
    assert_eq!(saved.status, 204);
    assert_eq!(world.push.subscriptions(id).len(), 1);
    browser.post("/notifications/settings", &[("enabled", "off")]);
    assert!(!world.push.enabled(id));
    browser.post("/notifications/settings", &[("enabled", "on")]);
    assert!(world.push.enabled(id));
    assert_eq!(location(&browser.post("/notifications/test", &[])), "/notifications?m=test-sent");
    browser.post("/notifications/unsubscribe", &[("endpoint", endpoint)]);
    assert!(world.push.subscriptions(id).is_empty());
}

#[test]
fn static_files_and_unknown_pages() {
    let world = world();
    let mut browser = Browser::new(&world, 19);
    assert_eq!(browser.get("/sw.js").status, 200);
    assert_eq!(browser.get("/manifest.webmanifest").header("content-type"), Some("application/manifest+json"));
    let missing = browser.get("/nope");
    assert_eq!(missing.status, 404);
    let page = body(&browser.get("/login?m=%3Cscript%3E"));
    assert!(!page.contains("<script>"));
}

#[test]
fn changes_have_a_budget_per_player() {
    let world = world();
    let mut browser = Browser::new(&world, 40);
    browser.signup("Racer", "takedown99");
    browser.get("/friends");
    for _ in 0..30 {
        assert_eq!(browser.post("/friends/remove", &[("name", "Nobody")]).status, 303);
    }
    assert_eq!(browser.post("/friends/remove", &[("name", "Nobody")]).status, 429, "the 31st change in a burst waits");
    let mut other = Browser::new(&world, 40);
    other.signup("Other", "takedown99");
    other.get("/friends");
    assert_eq!(other.post("/friends/remove", &[("name", "Nobody")]).status, 303, "other players are unaffected");
}
