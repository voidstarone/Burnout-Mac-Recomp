//! The friends page: the same list as the game's Friends menu, through the
//! same friend service and store (crate::lobby::friend_service), so a
//! change here reaches a player's game at once and nothing either side
//! writes is lost.
//!
//! "Add friend" answers the same whether or not the name exists (no
//! account probing through the answer), and unknown names count against
//! the player and the address in the probe throttle.

use super::form::Form;
use super::html::{self, csrf_field, notice, page, Section, Tone};
use super::http::Response;
use super::site::{address_key, Site, Visit};
use crate::accounts::AccountName;
use crate::friends::{FriendError, MAX_RELATIONS_PER_USER};
use crate::lobby::friend_service::FriendView;

fn user_key(visit: &Visit) -> String {
    visit.account.as_ref().map_or_else(String::new, |account| format!("user:{}", account.id))
}

fn action(csrf: &str, path: &str, name: &str, label: &str, class: &str) -> String {
    format!(
        r#"<form method="post" action="{path}" class="inline">{}<input type="hidden" name="name" value="{}"><button type="submit" class="{class}">{label}</button></form>"#,
        csrf_field(csrf),
        html::esc(name)
    )
}

fn section(title: &str, empty: &str, rows: Vec<String>) -> String {
    let body = if rows.is_empty() {
        format!(r#"<p class="empty">{empty}</p>"#)
    } else {
        format!(r#"<ul class="people">{}</ul>"#, rows.concat())
    };
    format!(r#"<section class="card"><h2>{title}</h2>{body}</section>"#)
}

fn row(view: &FriendView, status: &str, buttons: &[String]) -> String {
    format!(
        r#"<li><span class="person"><span class="name">{}</span>{status}</span><span class="buttons">{}</span></li>"#,
        html::esc(&view.name),
        buttons.concat()
    )
}

fn message(code: Option<&str>, name: Option<&str>) -> String {
    let name = name.unwrap_or("that player");
    match code {
        Some("welcome") => notice(Tone::Good, "Welcome to Paradise City! Add your friends by their in-game names."),
        Some("requested") => notice(Tone::Good, "If a racer by that name exists, they now have your friend request."),
        Some("friends") => notice(Tone::Good, &format!("You and {name} are friends now.")),
        Some("accepted") => notice(Tone::Good, &format!("You and {name} are friends now.")),
        Some("removed") => notice(Tone::Good, &format!("{name} is off your list.")),
        Some("blocked") => notice(Tone::Good, &format!("{name} is blocked and can't send you requests.")),
        Some("unblocked") => notice(Tone::Good, &format!("{name} is unblocked.")),
        Some("unchanged") => notice(Tone::Bad, "Nothing changed."),
        Some("yourself") => notice(Tone::Bad, "You can't add yourself."),
        Some("full") => notice(Tone::Bad, "Your friends list is full."),
        Some("bad-name") => notice(Tone::Bad, "Names are 3 to 16 letters, digits, _ or -."),
        Some("slow-down") => notice(Tone::Bad, "Too many requests to unknown names. Wait a few minutes."),
        Some("error") => notice(Tone::Bad, "Something went wrong. Try again later."),
        _ => String::new(),
    }
}

pub fn friends_page(site: &Site, visit: &Visit, code: Option<&str>, name: Option<&str>) -> Response {
    let csrf = site.csrf_token(visit);
    let Some(account) = &visit.account else {
        return Response::see_other("/login");
    };
    // The name shown in a message must be one on the player's own list.
    let list = site.services.friends.overview(account.id);
    let name =
        name.and_then(|n| list.iter().find(|view| view.name.eq_ignore_ascii_case(n)).map(|view| view.name.as_str()));
    let (mut friends, mut incoming, mut outgoing, mut blocked) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for view in &list {
        let s = view.standing;
        if s.blocked {
            blocked.push(row(view, "", &[action(&csrf, "/friends/unblock", &view.name, "Unblock", "secondary")]));
        } else if s.friends {
            let status = if view.online {
                r#"<span class="status online">Online now</span>"#
            } else {
                r#"<span class="status">Offline</span>"#
            };
            friends.push(row(
                view,
                status,
                &[
                    action(&csrf, "/friends/remove", &view.name, "Remove", "secondary"),
                    action(&csrf, "/friends/block", &view.name, "Block", "danger"),
                ],
            ));
        } else if s.request_received {
            incoming.push(row(
                view,
                "",
                &[
                    action(&csrf, "/friends/accept", &view.name, "Accept", ""),
                    action(&csrf, "/friends/remove", &view.name, "Decline", "secondary"),
                    action(&csrf, "/friends/block", &view.name, "Block", "danger"),
                ],
            ));
        } else if s.request_sent {
            outgoing.push(row(view, "", &[action(&csrf, "/friends/remove", &view.name, "Cancel", "secondary")]));
        }
    }
    let online = list.iter().filter(|view| view.online).count();
    let main = format!(
        r#"<h1>Friends <span class="count">{online} online</span></h1>
{message}
<section class="card">
<h2>Add a friend</h2>
<form method="post" action="/friends/add" class="row">
{csrf_field}
<input name="name" required minlength="3" maxlength="16" placeholder="Their in-game name" autocapitalize="off" spellcheck="false" aria-label="Name">
<button type="submit">Send request</button>
</form>
</section>
{incoming}
{friends}
{outgoing}
{blocked}"#,
        message = message(code, name),
        csrf_field = csrf_field(&csrf),
        incoming = if incoming.is_empty() { String::new() } else { section("Requests for you", "", incoming) },
        friends = section("Your friends", "No friends yet. Send a request above, or accept one in the game.", friends),
        outgoing = if outgoing.is_empty() { String::new() } else { section("Waiting for an answer", "", outgoing) },
        blocked = if blocked.is_empty() { String::new() } else { section("Blocked", "", blocked) },
    );
    Response::html(200, page("Friends", Section::Friends, &visit.viewer(&csrf), &main))
}

fn back(code: &str, name: Option<&str>) -> Response {
    match name {
        // Names are checked (AccountName), so they are safe in a URL.
        Some(name) => Response::see_other(&format!("/friends?m={code}&n={name}")),
        None => Response::see_other(&format!("/friends?m={code}")),
    }
}

fn error_code(error: &FriendError) -> &'static str {
    match error {
        FriendError::SameUser => "yourself",
        FriendError::ListFull => "full",
        FriendError::Internal(reason) => {
            eprintln!("[web] {reason}");
            "error"
        }
    }
}

pub fn add(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let Some(me) = visit.account.clone() else {
        return Response::see_other("/login");
    };
    let Ok(name) = AccountName::parse(form.get("name").unwrap_or("").trim().as_bytes()) else {
        return back("bad-name", None);
    };
    let services = &site.services;
    let keys = [user_key(visit), address_key(visit.peer)];
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    if !services.probes.allowed(&keys) {
        return back("slow-down", None);
    }
    let Some(other) = services.accounts.find_by_name(&name) else {
        services.probes.record_failure(&keys);
        // The same answer as for a player who exists.
        return back("requested", None);
    };
    match services.friends.add(me.id, other.id) {
        Ok(crate::friends::RequestOutcome::BecameFriends) => back("friends", Some(other.name.as_str())),
        // No name in the answer: it reads the same for a name that does not exist.
        Ok(_) => back("requested", None),
        // A full list is only news when it is the visitor's own: someone
        // else's would tell that the name exists.
        Err(FriendError::ListFull) if services.friends.overview(me.id).len() < MAX_RELATIONS_PER_USER => {
            back("requested", None)
        }
        Err(e) => back(error_code(&e), None),
    }
}

/// Accept, remove (also decline and cancel), block and unblock: only for
/// players already on the visitor's list.
pub fn change(site: &Site, visit: &mut Visit, path: &str, form: &Form) -> Response {
    let Some(me) = visit.account.clone() else {
        return Response::see_other("/login");
    };
    let Ok(name) = AccountName::parse(form.get("name").unwrap_or("").as_bytes()) else {
        return back("unchanged", None);
    };
    let services = &site.services;
    let Some(other) = services.accounts.find_by_name(&name) else {
        return back("unchanged", None);
    };
    let on_list = services.friends.overview(me.id).iter().any(|view| view.name == other.name.as_str());
    if !on_list {
        return back("unchanged", None);
    }
    let shown = Some(other.name.as_str());
    let friends = &services.friends;
    let result = match path {
        "/friends/accept" => friends.accept(me.id, other.id).map(|done| if done { "accepted" } else { "unchanged" }),
        "/friends/remove" => friends.remove(me.id, other.id).map(|done| if done { "removed" } else { "unchanged" }),
        "/friends/block" => friends.block(me.id, other.id).map(|()| "blocked"),
        _ => friends.unblock(me.id, other.id).map(|done| if done { "unblocked" } else { "unchanged" }),
    };
    match result {
        Ok("unchanged") => back("unchanged", None),
        Ok(code) => back(code, shown),
        Err(e) => back(error_code(&e), None),
    }
}
