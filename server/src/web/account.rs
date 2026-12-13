//! Sign up, log in and the account page.
//!
//! The same accounts as the game: a name and password made here sign in to
//! the game and the other way round. Names follow the game's rules
//! (crate::accounts::AccountName); passwords must also fit the game
//! (printable ASCII, crate::lobby::password), and a password set on the
//! website must in addition be [`MIN_WEB_PASSWORD_LEN`] to
//! [`MAX_WEB_PASSWORD_LEN`] characters and differ from the name.
//!
//! Failed log-ins count in the game's own throttle (per account and per
//! address), so guesses spread over both places add up. The answer to a
//! failed log-in never says whether the name exists, and takes as long
//! either way (crate::accounts hashes against a dummy for unknown names).

use super::form::Form;
use super::html::{self, csrf_field, notice, page, Section, Tone};
use super::http::Response;
use super::recovery;
use super::site::{address_key, Site, Visit};
use crate::accounts::{AccountError, AccountName, UserId, VerifiedAccount};
use crate::lobby::password::{Password, MAX_PASSWORD_LEN};
use crate::login_guard::loggable_name;

/// Shortest password the website accepts for a new account or a change.
pub const MIN_WEB_PASSWORD_LEN: usize = 8;
/// Longest password the website accepts for a new account or a change: what
/// the game's sign-in box takes. The protocol carries up to
/// [`MAX_PASSWORD_LEN`] characters, but the box stops at 19 (measured
/// 2026-12-13: a 29-character password arrived as its first 19), so a longer
/// password set here could never be typed in the game.
pub const MAX_WEB_PASSWORD_LEN: usize = 19;

const WRONG_LOGIN: &str = "Wrong name or password.";
pub(super) const THROTTLED: &str = "Too many attempts. Wait a few minutes, then try again.";
pub(super) const BUSY: &str = "The server is busy. Try again in a moment.";
pub(super) const FAILED: &str = "Something went wrong. Try again later.";

/// Why a new password is refused.
pub(super) fn new_password_problem(name: &str, password: &str, confirm: &str) -> Option<String> {
    if password != confirm {
        return Some("The two passwords differ.".to_owned());
    }
    if password.len() < MIN_WEB_PASSWORD_LEN || password.len() > MAX_WEB_PASSWORD_LEN {
        return Some(format!(
            "Use {MIN_WEB_PASSWORD_LEN} to {MAX_WEB_PASSWORD_LEN} characters: the game's sign-in box cannot take longer passwords."
        ));
    }
    if !password.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return Some(
            "Use letters, digits, spaces and the symbols on a US keyboard: the game cannot type other characters."
                .to_owned(),
        );
    }
    if password.eq_ignore_ascii_case(name) {
        return Some("Your password must not be your name.".to_owned());
    }
    None
}

pub(super) fn field<'a>(form: &'a Form, name: &str) -> &'a str {
    form.get(name).unwrap_or("")
}

pub fn signup_page(site: &Site, visit: &Visit, problem: Option<&str>, name: &str) -> Response {
    let csrf = site.csrf_token(visit);
    let problem = problem.map(|text| notice(Tone::Bad, text)).unwrap_or_default();
    let main = format!(
        r#"<section class="card narrow">
<h1>Sign up</h1>
<p>One account for the game and this site.</p>
{problem}
<form method="post" action="/signup" class="stack">
{csrf}
<label>Name <input name="name" value="{name}" required minlength="3" maxlength="16" pattern="[A-Za-z][A-Za-z0-9_\-]{{2,15}}" autocomplete="username" autocapitalize="off" spellcheck="false"></label>
<p class="hint">3 to 16 letters, digits, _ or -, starting with a letter. Your friends see it.</p>
<label>Password <input type="password" name="password" required minlength="{min}" maxlength="{max}" autocomplete="new-password"></label>
<label>Password again <input type="password" name="confirm" required minlength="{min}" maxlength="{max}" autocomplete="new-password"></label>
<p class="hint">{min} to {max} characters (the game's limit).</p>
<button type="submit">Create account</button>
</form>
<p>Already racing? <a href="/login">Log in</a>.</p>
</section>"#,
        csrf = csrf_field(&csrf),
        name = html::esc(name),
        min = MIN_WEB_PASSWORD_LEN,
        max = MAX_WEB_PASSWORD_LEN,
    );
    let status = if problem.is_empty() { 200 } else { 422 };
    Response::html(status, page("Sign up", Section::SignUp, &visit.viewer(&csrf), &main))
}

pub fn signup(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let raw_name = field(form, "name").trim();
    let (password, confirm) = (field(form, "password"), field(form, "confirm"));
    let shown_name = if raw_name.len() <= 16 { raw_name } else { "" };
    let name = match AccountName::parse(raw_name.as_bytes()) {
        Ok(name) => name,
        Err(e) => return signup_page(site, visit, Some(&format!("That name won't work: {e}.")), shown_name),
    };
    if let Some(problem) = new_password_problem(name.as_str(), password, confirm) {
        return signup_page(site, visit, Some(&problem), shown_name);
    }
    let address = address_key(visit.peer);
    let services = &site.services;
    if !services.probes.allowed(&[&address]) {
        return signup_page(site, visit, Some(THROTTLED), shown_name).with_status(429);
    }
    let Some(slot) = services.signups.reserve(visit.peer) else {
        eprintln!("[web] security: sign-up refused, limit reached: {}", visit.peer);
        return signup_page(
            site,
            visit,
            Some("No more new accounts from your network today. Try again tomorrow."),
            shown_name,
        )
        .with_status(429);
    };
    let Ok(password) = Password::new(password.as_bytes()) else {
        return signup_page(site, visit, Some("That password won't work in the game."), shown_name);
    };
    match site.hashing.run(|| services.accounts.create(&name, &password)) {
        None => signup_page(site, visit, Some(BUSY), shown_name).with_status(503),
        Some(Err(AccountError::NameTaken)) => {
            services.probes.record_failure(&[&address]);
            signup_page(site, visit, Some("That name is taken. Pick another."), shown_name).with_status(409)
        }
        Some(Err(e)) => {
            eprintln!("[web] sign-up failed: {e}");
            signup_page(site, visit, Some("Something went wrong. Try again later."), shown_name).with_status(500)
        }
        Some(Ok(id)) => {
            slot.keep();
            services.logins.succeeded(&name, visit.peer);
            eprintln!("[web] account {} (user {id}) created from {}", name.as_str(), visit.peer);
            match services.accounts.find(id).map(|account| site.start_session(visit, account)) {
                Some(Ok(())) => recovery::first_code(site, visit, id, None, "/friends?m=welcome"),
                _ => Response::see_other("/login?m=created"),
            }
        }
    }
}

pub fn login_page(site: &Site, visit: &Visit, code: Option<&str>, problem: Option<&str>, name: &str) -> Response {
    let csrf = site.csrf_token(visit);
    let message = match (problem, code) {
        (Some(text), _) => notice(Tone::Bad, text),
        (None, Some("logged-out")) => notice(Tone::Good, "You are logged out."),
        (None, Some("created")) => notice(Tone::Good, "Account created. Log in to continue."),
        (None, Some("sign-in-first")) => notice(Tone::Bad, "Log in to see that page."),
        (None, Some("everywhere")) => notice(Tone::Good, "You are logged out everywhere."),
        _ => String::new(),
    };
    let main = format!(
        r#"<section class="card narrow">
<h1>Log in</h1>
{message}
<form method="post" action="/login" class="stack">
{csrf}
<label>Name <input name="name" value="{name}" required maxlength="16" autocomplete="username" autocapitalize="off" spellcheck="false"></label>
<label>Password <input type="password" name="password" required maxlength="{max}" autocomplete="current-password"></label>
<button type="submit">Log in</button>
</form>
<p><a href="/forgot">Forgot your password?</a></p>
<p>New to Paradise City? <a href="/signup">Sign up</a>.</p>
</section>"#,
        csrf = csrf_field(&csrf),
        name = html::esc(name),
        max = MAX_PASSWORD_LEN,
    );
    let status = if problem.is_some() { 401 } else { 200 };
    Response::html(status, page("Log in", Section::LogIn, &visit.viewer(&csrf), &main))
}

pub fn login(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let raw_name = field(form, "name").trim();
    let shown_name = if raw_name.len() <= 16 { raw_name } else { "" };
    let services = &site.services;
    let Ok(name) = AccountName::parse(raw_name.as_bytes()) else {
        services.logins.address_failed(visit.peer);
        return login_page(site, visit, None, Some(WRONG_LOGIN), shown_name);
    };
    let loggable = || loggable_name(services.accounts.as_ref(), &name);
    if !services.logins.allowed(&name, visit.peer) {
        eprintln!("[web] security: login refused, throttled: {} from {}", loggable(), visit.peer);
        return login_page(site, visit, None, Some(THROTTLED), shown_name).with_status(429);
    }
    let verified = match Password::new(field(form, "password").as_bytes()) {
        Ok(password) => match site.hashing.run(|| services.accounts.verify(&name, &password)) {
            Some(verified) => verified,
            None => return login_page(site, visit, None, Some(BUSY), shown_name).with_status(503),
        },
        Err(_) => None,
    };
    match verified {
        Some(account) => {
            services.logins.succeeded(&name, visit.peer);
            match site.start_session(visit, account) {
                Ok(()) => Response::see_other("/friends"),
                Err(e) => {
                    eprintln!("[web] session not started: {e}");
                    login_page(site, visit, None, Some(FAILED), shown_name).with_status(500)
                }
            }
        }
        None => {
            eprintln!("[web] security: login failed: {} from {}", loggable(), visit.peer);
            services.logins.failed(&name, visit.peer);
            login_page(site, visit, None, Some(WRONG_LOGIN), shown_name)
        }
    }
}

pub fn account_page(site: &Site, visit: &Visit, code: Option<&str>, problem: Option<&str>) -> Response {
    let csrf = site.csrf_token(visit);
    let Some(account) = &visit.account else {
        return Response::see_other("/login");
    };
    let message = match (problem, code) {
        (Some(text), _) => notice(Tone::Bad, text),
        (None, Some("password-changed")) => {
            notice(Tone::Good, "Password changed. Other browsers and the game's saved log-in were signed out, and notifications were turned off on every device.")
        }
        _ => String::new(),
    };
    let recovery = recovery::account_section(site, account, &csrf);
    let main = format!(
        r#"<h1>Account</h1>
{message}
<section class="card">
<h2>Racer</h2>
<p class="big-name">{name}</p>
<p class="hint">Sign in to the game's Online menu with this name and your password.</p>
</section>
<section class="card">
<h2>Change password</h2>
<form method="post" action="/account/password" class="stack">
{csrf_field}
<input type="text" name="username" value="{name}" autocomplete="username" hidden>
<label>Current password <input type="password" name="current" required maxlength="{max}" autocomplete="current-password"></label>
<label>New password <input type="password" name="password" required minlength="{min}" maxlength="{new_max}" autocomplete="new-password"></label>
<label>New password again <input type="password" name="confirm" required minlength="{min}" maxlength="{new_max}" autocomplete="new-password"></label>
<p class="hint">{min} to {new_max} characters (the game's sign-in box takes no more). Changing it signs out every other browser and the game's saved log-in, and removes every device from notifications.</p>
<button type="submit">Change password</button>
</form>
</section>
{recovery}
<section class="card">
<h2>Sessions</h2>
<p>Lost a device, or logged in somewhere shared? Log out of every browser and the game's saved log-in, and stop notifications on every device.</p>
<form method="post" action="/account/everywhere">{csrf_field}<button type="submit" class="danger">Log out everywhere</button></form>
</section>"#,
        name = html::esc(account.name.as_str()),
        csrf_field = csrf_field(&csrf),
        min = MIN_WEB_PASSWORD_LEN,
        max = MAX_PASSWORD_LEN,
        new_max = MAX_WEB_PASSWORD_LEN,
    );
    let status = if problem.is_some() { 422 } else { 200 };
    Response::html(status, page("Account", Section::Account, &visit.viewer(&csrf), &main))
}

/// Ends every web session, game token and push subscription of the
/// visitor's account: whoever held a session before keeps nothing, not even
/// notifications about the player's friends.
pub(super) fn revoke_everything(site: &Site, user: UserId) -> Result<(), String> {
    site.services.sessions.revoke_user(user).map_err(|e| e.to_string())?;
    site.services.game_tokens.revoke_user(user).map_err(|e| e.to_string())?;
    if let Some(push) = &site.services.push {
        push.store.remove_all(user).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Checks the signed-in player's current password from the form's
/// `current` field, counting a wrong one in the login throttle. The error
/// is the account page to answer with.
pub(super) fn check_current_password(
    site: &Site,
    visit: &Visit,
    account: &VerifiedAccount,
    form: &Form,
) -> Result<(), Response> {
    let services = &site.services;
    if !services.logins.allowed(&account.name, visit.peer) {
        return Err(account_page(site, visit, None, Some(THROTTLED)).with_status(429));
    }
    let current_ok = match Password::new(field(form, "current").as_bytes()) {
        Ok(current) => match site.hashing.run(|| services.accounts.verify(&account.name, &current)) {
            Some(verified) => verified.is_some_and(|verified| verified.id == account.id),
            None => return Err(account_page(site, visit, None, Some(BUSY)).with_status(503)),
        },
        Err(_) => false,
    };
    if !current_ok {
        eprintln!("[web] security: wrong current password: {} from {}", account.name.as_str(), visit.peer);
        services.logins.failed(&account.name, visit.peer);
        return Err(account_page(site, visit, None, Some("Your current password is wrong.")));
    }
    Ok(())
}

pub fn change_password(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let Some(account) = visit.account.clone() else {
        return Response::see_other("/login");
    };
    let services = &site.services;
    if let Some(problem) = new_password_problem(account.name.as_str(), field(form, "password"), field(form, "confirm"))
    {
        return account_page(site, visit, None, Some(&problem));
    }
    if let Err(response) = check_current_password(site, visit, &account, form) {
        return response;
    }
    let Ok(new) = Password::new(field(form, "password").as_bytes()) else {
        return account_page(site, visit, None, Some("That password won't work in the game."));
    };
    match site.hashing.run(|| services.accounts.set_password(account.id, &new)) {
        None => return account_page(site, visit, None, Some(BUSY)).with_status(503),
        Some(Err(e)) => {
            eprintln!("[web] password change failed: {e}");
            return account_page(site, visit, None, Some(FAILED)).with_status(500);
        }
        Some(Ok(())) => {}
    }
    eprintln!("[web] security: password changed: {} from {}", account.name.as_str(), visit.peer);
    if let Err(e) = revoke_everything(site, account.id) {
        eprintln!("[web] {e}");
    }
    match site.start_session(visit, account) {
        Ok(()) => Response::see_other("/account?m=password-changed"),
        Err(_) => Response::see_other("/login"),
    }
}

pub fn log_out_everywhere(site: &Site, visit: &mut Visit) -> Response {
    let Some(account) = &visit.account else {
        return Response::see_other("/login");
    };
    if let Err(e) = revoke_everything(site, account.id) {
        eprintln!("[web] {e}");
        return site.message_page(visit, 500, "Not done", FAILED);
    }
    site.end_session(visit);
    Response::see_other("/login?m=everywhere")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_password_rules() {
        assert_eq!(new_password_problem("Racer", "longenough", "longenough"), None);
        assert!(new_password_problem("Racer", "longenough", "different1").is_some());
        assert!(new_password_problem("Racer", "short", "short").is_some());
        assert_eq!(new_password_problem("Racer", &"x".repeat(19), &"x".repeat(19)), None, "the game's box holds 19");
        assert!(new_password_problem("Racer", &"x".repeat(20), &"x".repeat(20)).is_some());
        assert!(new_password_problem("Racer", "p\u{e4}sswords", "p\u{e4}sswords").is_some());
        assert!(new_password_problem("Racer12345", "RACER12345", "RACER12345").is_some());
    }
}
