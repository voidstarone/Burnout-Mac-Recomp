//! HTML for the website: escaping and the page frame.
//!
//! Every value that is not a constant of this crate goes through [`esc`]
//! before it reaches a page. Pages have no inline script or style (the CSP
//! forbids both): styling is `/style.css`, the one script `/app.js`.

/// Escapes text for HTML element content and quoted attribute values.
pub fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The hidden form field with the CSRF token.
pub fn csrf_field(token: &str) -> String {
    format!(r#"<input type="hidden" name="csrf" value="{}">"#, esc(token))
}

/// How a notice looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
}

/// A message at the top of a page.
pub fn notice(tone: Tone, text: &str) -> String {
    let class = match tone {
        Tone::Good => "notice good",
        Tone::Bad => "notice bad",
    };
    format!(r#"<p class="{class}" role="status">{}</p>"#, esc(text))
}

/// Which section of the site a page belongs to, for the navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Home,
    Friends,
    Notifications,
    Account,
    LogIn,
    SignUp,
}

/// Who is looking at the page.
pub struct Viewer<'a> {
    /// The signed-in player's name.
    pub name: Option<&'a str>,
    /// For the log-out form.
    pub csrf: &'a str,
}

fn nav_link(href: &str, label: &str, here: bool) -> String {
    let current = if here { r#" aria-current="page""# } else { "" };
    format!(r#"<a href="{href}"{current}>{label}</a>"#)
}

/// A whole page: head, header with navigation, `main` content, footer.
pub fn page(title: &str, section: Section, viewer: &Viewer, main: &str) -> String {
    let links = match viewer.name {
        Some(name) => format!(
            r#"{}{}{}<form method="post" action="/logout" class="inline">{}<button type="submit" class="link">Log out <span class="who">{}</span></button></form>"#,
            nav_link("/friends", "Friends", section == Section::Friends),
            nav_link("/notifications", "Notifications", section == Section::Notifications),
            nav_link("/account", "Account", section == Section::Account),
            csrf_field(viewer.csrf),
            esc(name),
        ),
        None => format!(
            "{}{}",
            nav_link("/login", "Log in", section == Section::LogIn),
            nav_link("/signup", "Sign up", section == Section::SignUp),
        ),
    };
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>{title} · Burnout Paradise Online</title>
<meta name="theme-color" content="#ffffff">
<meta name="color-scheme" content="light">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-title" content="Paradise">
<meta name="apple-mobile-web-app-status-bar-style" content="default">
<link rel="manifest" href="/manifest.webmanifest">
<link rel="icon" href="/icon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="stylesheet" href="/style.css">
<script src="/app.js" defer></script>
</head>
<body>
<header class="top">
<a class="brand" href="/"><span class="brand-burnout">Burnout</span><span class="brand-paradise">Paradise</span><span class="brand-online">Online</span></a>
<nav>{links}</nav>
</header>
<main>
{main}
</main>
<footer>Community server for the Burnout Paradise port. Not affiliated with EA or Criterion.</footer>
</body>
</html>
"##,
        title = esc(title),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_covers_markup_and_both_quotes() {
        assert_eq!(esc(r#"<script>"x"&'y'</script>"#), "&lt;script&gt;&quot;x&quot;&amp;&#39;y&#39;&lt;/script&gt;");
    }

    #[test]
    fn page_escapes_the_title_and_name() {
        let html = page("<b>", Section::Home, &Viewer { name: Some("<i>"), csrf: "\"t" }, "");
        assert!(html.contains("&lt;b&gt;") && html.contains("&lt;i&gt;") && html.contains("&quot;t"));
        assert!(!html.contains("<b>") && !html.contains("<i>"));
        assert!(!html.contains("style="), "no inline style: the CSP refuses it");
    }
}
