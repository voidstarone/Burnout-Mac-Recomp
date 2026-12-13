//! Form bodies, cookies and push subscriptions from arbitrary bytes: no
//! panic, and only subscriptions to the known push services are accepted.
#![no_main]

use libfuzzer_sys::fuzz_target;
use paradise_server::push::subscriptions::{EndpointPolicy, Subscription};
use paradise_server::web::form::{cookie, Form, MAX_VALUE_LEN};

fuzz_target!(|data: &[u8]| {
    if let Ok(form) = Form::parse(data) {
        for name in ["csrf", "name", "password", "endpoint", "p256dh", "auth"] {
            assert!(form.get(name).is_none_or(|value| value.len() <= MAX_VALUE_LEN));
        }
        let field = |name| form.get(name).unwrap_or("");
        if let Ok(subscription) = Subscription::parse(field("endpoint"), field("p256dh"), field("auth"), &EndpointPolicy::public()) {
            assert!(subscription.endpoint().starts_with("https://"));
            assert!(EndpointPolicy::public().allows(subscription.endpoint()));
        }
    }
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = cookie(text, "__Host-anon");
    }
});
