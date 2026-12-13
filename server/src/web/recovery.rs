//! Forgot password: recovery codes on the website (crate::recovery_codes).
//!
//! A player sees their code once: after sign-up, after a reset, and when
//! they ask the account page for a new one (which needs their current
//! password, so a borrowed session cannot take the account for good).
//! `/forgot` takes the name, the code and a new password; it signs out
//! everything the account had, like a password change, and gives a new code.
//!
//! Wrong codes count in the game's login throttle (per account and per
//! address), together with wrong passwords. The answer never says whether
//! the name exists or has a code.

use super::account::{
    check_current_password, field, new_password_problem, revoke_everything, BUSY, FAILED, MAX_WEB_PASSWORD_LEN,
    MIN_WEB_PASSWORD_LEN, THROTTLED,
};
use super::form::Form;
use super::html::{self, csrf_field, notice, page, Section, Tone};
use super::http::Response;
use super::site::{Site, Visit};
use crate::accounts::{AccountName, UserId, VerifiedAccount};
use crate::lobby::password::{Password, MAX_PASSWORD_LEN};
use crate::recovery_codes::RecoveryCode;

const WRONG_CODE: &str = "Wrong name or recovery code.";

/// The page that shows a code, once. `done` is a notice above it; `next`
/// is where the player goes on.
fn code_page(site: &Site, visit: &Visit, code: &RecoveryCode, done: Option<&str>, next: &str) -> Response {
    let csrf = site.csrf_token(visit);
    let done = done.map(|text| notice(Tone::Good, text)).unwrap_or_default();
    let main = format!(
        r#"<section class="card narrow">
<h1>Save your recovery code</h1>
{done}
<p>If you forget your password, this code lets you set a new one. It is shown only now: write it down or keep it in your password manager.</p>
<p class="recovery-code">{code}</p>
<p class="hint">Each reset gives you a new code. A new code from your account page replaces this one.</p>
<p><a class="button" href="{next}">I saved it</a></p>
</section>"#,
        code = html::esc(&code.display()),
        next = html::esc(next),
    );
    Response::html(200, page("Recovery code", Section::Account, &visit.viewer(&csrf), &main))
}

/// Gives `user` a code and shows it; if that fails, goes on to `next`
/// (the account page then says there is no code).
pub(super) fn first_code(site: &Site, visit: &Visit, user: UserId, done: Option<&str>, next: &str) -> Response {
    match site.services.recovery.issue(user) {
        Ok(code) => code_page(site, visit, &code, done, next),
        Err(e) => {
            eprintln!("[web] recovery code not issued for user {user}: {e}");
            Response::see_other(next)
        }
    }
}

/// The account page's recovery code card.
pub(super) fn account_section(site: &Site, account: &VerifiedAccount, csrf: &str) -> String {
    let status = if site.services.recovery.has_code(account.id) {
        r#"<p>You have a recovery code for a forgotten password. Lost it? Make a new one: the old one stops working.</p>"#
            .to_owned()
    } else {
        notice(Tone::Bad, "You have no recovery code. Without one, a forgotten password cannot be reset.")
    };
    format!(
        r#"<section class="card">
<h2>Recovery code</h2>
{status}
<form method="post" action="/account/recovery" class="stack">
{csrf_field}
<input type="text" name="username" value="{name}" autocomplete="username" hidden>
<label>Current password <input type="password" name="current" required maxlength="{max}" autocomplete="current-password"></label>
<button type="submit" class="secondary">Make a new recovery code</button>
</form>
</section>"#,
        csrf_field = csrf_field(csrf),
        name = html::esc(account.name.as_str()),
        max = MAX_PASSWORD_LEN,
    )
}

/// `POST /account/recovery`: a new code for the signed-in player.
pub fn new_code(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let Some(account) = visit.account.clone() else {
        return Response::see_other("/login");
    };
    if let Err(response) = check_current_password(site, visit, &account, form) {
        return response;
    }
    match site.services.recovery.issue(account.id) {
        Ok(code) => {
            eprintln!("[web] security: new recovery code: {} from {}", account.name.as_str(), visit.peer);
            code_page(site, visit, &code, None, "/account")
        }
        Err(e) => {
            eprintln!("[web] recovery code not issued: {e}");
            super::account::account_page(site, visit, None, Some(FAILED)).with_status(500)
        }
    }
}

pub fn forgot_page(site: &Site, visit: &Visit, problem: Option<&str>, name: &str) -> Response {
    let csrf = site.csrf_token(visit);
    let shown = problem.map(|text| notice(Tone::Bad, text)).unwrap_or_default();
    let main = format!(
        r#"<section class="card narrow">
<h1>Forgot password</h1>
{shown}
<form method="post" action="/forgot" class="stack">
{csrf}
<label>Name <input name="name" value="{name}" required maxlength="16" autocomplete="username" autocapitalize="off" spellcheck="false"></label>
<label>Recovery code <input name="code" required maxlength="40" autocomplete="off" autocapitalize="characters" spellcheck="false"></label>
<label>New password <input type="password" name="password" required minlength="{min}" maxlength="{max}" autocomplete="new-password"></label>
<label>New password again <input type="password" name="confirm" required minlength="{min}" maxlength="{max}" autocomplete="new-password"></label>
<p class="hint">{min} to {max} characters. Resetting signs out every browser and the game's saved log-in, removes every device from notifications, and gives you a new recovery code.</p>
<button type="submit">Reset password</button>
</form>
<p class="hint">You got your recovery code when you signed up. Without it, the password cannot be reset.</p>
<p><a href="/login">Back to log in</a></p>
</section>"#,
        csrf = csrf_field(&csrf),
        name = html::esc(name),
        min = MIN_WEB_PASSWORD_LEN,
        max = MAX_WEB_PASSWORD_LEN,
    );
    let status = match problem {
        None => 200,
        Some(WRONG_CODE) => 401,
        Some(_) => 422,
    };
    Response::html(status, page("Forgot password", Section::LogIn, &visit.viewer(&csrf), &main))
}

/// `POST /forgot`: a new password for the holder of the account's code.
pub fn forgot(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let raw_name = field(form, "name").trim();
    let shown_name = if raw_name.len() <= 16 { raw_name } else { "" };
    let services = &site.services;
    let Ok(name) = AccountName::parse(raw_name.as_bytes()) else {
        services.logins.address_failed(visit.peer);
        return forgot_page(site, visit, Some(WRONG_CODE), shown_name);
    };
    if !services.logins.allowed(&name, visit.peer) {
        eprintln!("[web] security: reset refused, throttled: {} from {}", name.as_str(), visit.peer);
        return forgot_page(site, visit, Some(THROTTLED), shown_name).with_status(429);
    }
    let (password, confirm) = (field(form, "password"), field(form, "confirm"));
    if let Some(problem) = new_password_problem(name.as_str(), password, confirm) {
        return forgot_page(site, visit, Some(&problem), shown_name);
    }
    let code = RecoveryCode::parse(field(form, "code"));
    let account = services
        .accounts
        .find_by_name(&name)
        .filter(|account| code.as_ref().is_some_and(|code| services.recovery.matches(account.id, code)));
    let Some(account) = account else {
        eprintln!("[web] security: reset with a wrong recovery code: {} from {}", name.as_str(), visit.peer);
        services.logins.failed(&name, visit.peer);
        return forgot_page(site, visit, Some(WRONG_CODE), shown_name);
    };
    let Ok(new) = Password::new(password.as_bytes()) else {
        return forgot_page(site, visit, Some("That password won't work in the game."), shown_name);
    };
    match site.hashing.run(|| services.accounts.set_password(account.id, &new)) {
        None => return forgot_page(site, visit, Some(BUSY), shown_name).with_status(503),
        Some(Err(e)) => {
            eprintln!("[web] password reset failed: {e}");
            return forgot_page(site, visit, Some(FAILED), shown_name).with_status(500);
        }
        Some(Ok(())) => {}
    }
    eprintln!("[web] security: password reset with a recovery code: {} from {}", account.name.as_str(), visit.peer);
    services.logins.succeeded(&account.name, visit.peer);
    if let Err(e) = revoke_everything(site, account.id) {
        eprintln!("[web] {e}");
    }
    let id = account.id;
    if site.start_session(visit, account).is_err() {
        return Response::see_other("/login");
    }
    first_code(
        site,
        visit,
        id,
        Some("Password changed. Every browser and the game's saved log-in were signed out, and notifications were turned off on every device. Your old recovery code no longer works."),
        "/friends",
    )
}
