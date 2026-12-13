//! Notification settings: the player's on/off switch, this browser's push
//! subscription (made by `/app.js` with the browser's Push API and sent
//! here), a test notification, and removing every device.

use super::form::Form;
use super::html::{self, csrf_field, notice, page as frame, Section, Tone};
use super::http::Response;
use super::site::{PushFeature, Site, Visit};
use crate::push::subscriptions::Subscription;
use crate::push::TestOutcome;

fn feature(site: &Site) -> Option<&PushFeature> {
    site.services.push.as_ref()
}

pub fn page(site: &Site, visit: &Visit, code: Option<&str>) -> Response {
    let csrf = site.csrf_token(visit);
    let Some(account) = &visit.account else {
        return Response::see_other("/login");
    };
    let Some(push) = feature(site) else {
        let main =
            r#"<h1>Notifications</h1><section class="card"><p>This server does not send notifications.</p></section>"#;
        return Response::html(200, frame("Notifications", Section::Notifications, &visit.viewer(&csrf), main));
    };
    let enabled = push.store.enabled(account.id);
    let devices = push.store.subscriptions(account.id).len();
    let message = match code {
        Some("on") => notice(Tone::Good, "Notifications are on."),
        Some("off") => notice(Tone::Good, "Notifications are off. Your devices stay registered."),
        Some("test-sent") => notice(Tone::Good, "Test notification sent. It should arrive within a few seconds."),
        Some("test-none") => {
            notice(Tone::Bad, "No device is registered yet. Turn notifications on for this device first.")
        }
        Some("test-soon") => notice(Tone::Bad, "One test at a time. Wait half a minute."),
        Some("test-busy") => notice(Tone::Bad, "The server is busy. Try again in a moment."),
        Some("forgotten") => notice(Tone::Good, "All devices removed."),
        Some("error") => notice(Tone::Bad, "Something went wrong. Try again later."),
        _ => String::new(),
    };
    let (switch_label, switch_value, state) = if enabled {
        ("Turn off for all devices", "off", r#"<span class="status online">On</span>"#)
    } else {
        ("Turn on", "on", r#"<span class="status">Off</span>"#)
    };
    let device_text = match devices {
        0 => "No devices registered.".to_owned(),
        1 => "1 device registered.".to_owned(),
        n => format!("{n} devices registered."),
    };
    let main = format!(
        r#"<h1>Notifications</h1>
{message}
<section class="card">
<h2>Friend started playing {state}</h2>
<p>Get a notification when one of your friends signs in to Paradise City. One per session: a quick reconnect does not count.</p>
<form method="post" action="/notifications/settings" class="inline">{csrf_field}<input type="hidden" name="enabled" value="{switch_value}"><button type="submit" class="secondary">{switch_label}</button></form>
</section>
<section class="card" id="push" data-key="{key}" data-csrf="{csrf_attr}">
<h2>This device</h2>
<p id="push-status" aria-live="polite">Checking this browser…</p>
<div class="actions">
<button type="button" id="push-on" hidden>Notify me on this device</button>
<button type="button" id="push-off" class="secondary" hidden>Stop on this device</button>
</div>
</section>
<section class="card">
<h2>All devices</h2>
<p>{device_text}</p>
<div class="actions">
<form method="post" action="/notifications/test" class="inline">{csrf_field}<button type="submit" class="secondary">Send a test</button></form>
<form method="post" action="/notifications/forget" class="inline">{csrf_field}<button type="submit" class="danger">Remove all devices</button></form>
</div>
</section>
<section class="card">
<h2>iPhone and iPad</h2>
<p>Safari sends notifications only to web apps on the Home Screen (iOS 16.4 or later). Tap <strong>Share</strong>, then <strong>Add to Home Screen</strong>, open Burnout Paradise Online from the Home Screen, log in, and turn notifications on here.</p>
</section>"#,
        csrf_field = csrf_field(&csrf),
        key = html::esc(&push.public_key),
        csrf_attr = html::esc(&csrf),
    );
    Response::html(200, frame("Notifications", Section::Notifications, &visit.viewer(&csrf), &main))
}

pub fn settings(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let (Some(account), Some(push)) = (&visit.account, feature(site)) else {
        return Response::see_other("/notifications");
    };
    let enabled = match form.get("enabled") {
        Some("on") => true,
        Some("off") => false,
        _ => return Response::see_other("/notifications"),
    };
    match push.store.set_enabled(account.id, enabled) {
        Ok(()) => Response::see_other(if enabled { "/notifications?m=on" } else { "/notifications?m=off" }),
        Err(e) => {
            eprintln!("[web] {e}");
            Response::see_other("/notifications?m=error")
        }
    }
}

/// From `/app.js`: this browser's new subscription.
pub fn subscribe(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let (Some(account), Some(push)) = (&visit.account, feature(site)) else {
        return Response::text(404, "no push\n");
    };
    let field = |name: &str| form.get(name).unwrap_or("");
    let subscription = match Subscription::parse(field("endpoint"), field("p256dh"), field("auth"), &push.policy) {
        Ok(subscription) => subscription,
        Err(e) => {
            eprintln!("[web] push subscription refused for user {}: {e}", account.id);
            return Response::text(422, "This browser's push service is not supported.\n");
        }
    };
    let host = subscription.host();
    match push.store.add(account.id, subscription) {
        Ok(()) => {
            eprintln!("[web] user {} subscribed via {host}", account.id);
            Response::new(204)
        }
        Err(e) => {
            eprintln!("[web] {e}");
            Response::text(500, "Not saved.\n")
        }
    }
}

/// From `/app.js`: this browser unsubscribed.
pub fn unsubscribe(site: &Site, visit: &mut Visit, form: &Form) -> Response {
    let (Some(account), Some(push)) = (&visit.account, feature(site)) else {
        return Response::text(404, "no push\n");
    };
    match push.store.remove(account.id, form.get("endpoint").unwrap_or("")) {
        Ok(_) => Response::new(204),
        Err(e) => {
            eprintln!("[web] {e}");
            Response::text(500, "Not saved.\n")
        }
    }
}

pub fn test(site: &Site, visit: &mut Visit) -> Response {
    let (Some(account), Some(push)) = (&visit.account, feature(site)) else {
        return Response::see_other("/notifications");
    };
    let code = match push.notifier.send_test(account.id) {
        TestOutcome::Queued => "test-sent",
        TestOutcome::NoDevices => "test-none",
        TestOutcome::TooSoon => "test-soon",
        TestOutcome::Busy => "test-busy",
    };
    Response::see_other(&format!("/notifications?m={code}"))
}

pub fn forget(site: &Site, visit: &mut Visit) -> Response {
    let (Some(account), Some(push)) = (&visit.account, feature(site)) else {
        return Response::see_other("/notifications");
    };
    match push.store.remove_all(account.id) {
        Ok(()) => Response::see_other("/notifications?m=forgotten"),
        Err(e) => {
            eprintln!("[web] {e}");
            Response::see_other("/notifications?m=error")
        }
    }
}
