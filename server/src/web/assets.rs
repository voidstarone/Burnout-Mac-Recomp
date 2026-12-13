//! The site's static files, built into the binary: nothing is read from
//! disk at run time, so no request path ever reaches the file system.

use super::http::Response;

struct Asset {
    path: &'static str,
    content_type: &'static str,
    cache: &'static str,
    body: &'static [u8],
}

/// Revalidated often: a new server version shows within minutes.
const SHORT: &str = "public, max-age=300";

const ASSETS: &[Asset] = &[
    Asset {
        path: "/style.css",
        content_type: "text/css; charset=utf-8",
        cache: SHORT,
        body: include_bytes!("static/style.css"),
    },
    Asset {
        path: "/app.js",
        content_type: "text/javascript; charset=utf-8",
        cache: SHORT,
        body: include_bytes!("static/app.js"),
    },
    // The service worker is always checked for updates.
    Asset {
        path: "/sw.js",
        content_type: "text/javascript; charset=utf-8",
        cache: "no-cache",
        body: include_bytes!("static/sw.js"),
    },
    Asset {
        path: "/manifest.webmanifest",
        content_type: "application/manifest+json",
        cache: SHORT,
        body: include_bytes!("static/manifest.webmanifest"),
    },
    Asset {
        path: "/skyline.svg",
        content_type: "image/svg+xml",
        cache: "public, max-age=86400",
        body: include_bytes!("static/skyline.svg"),
    },
    Asset {
        path: "/icon.svg",
        content_type: "image/svg+xml",
        cache: "public, max-age=86400",
        body: include_bytes!("static/icon.svg"),
    },
    Asset {
        path: "/icon-192.png",
        content_type: "image/png",
        cache: "public, max-age=86400",
        body: include_bytes!("static/icon-192.png"),
    },
    Asset {
        path: "/icon-512.png",
        content_type: "image/png",
        cache: "public, max-age=86400",
        body: include_bytes!("static/icon-512.png"),
    },
    Asset {
        path: "/apple-touch-icon.png",
        content_type: "image/png",
        cache: "public, max-age=86400",
        body: include_bytes!("static/apple-touch-icon.png"),
    },
    Asset {
        path: "/favicon.ico",
        content_type: "image/png",
        cache: "public, max-age=86400",
        body: include_bytes!("static/icon-192.png"),
    },
    Asset {
        path: "/robots.txt",
        content_type: "text/plain; charset=utf-8",
        cache: SHORT,
        body: b"User-agent: *\nDisallow: /friends\nDisallow: /account\nDisallow: /notifications\n",
    },
];

/// The response for a static file, if `path` is one.
pub fn lookup(path: &str) -> Option<Response> {
    ASSETS.iter().find(|asset| asset.path == path).map(|asset| {
        Response::new(200)
            .with_header("content-type", asset.content_type)
            .with_header("cache-control", asset.cache)
            .with_body(asset.body.to_vec())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_paths_only() {
        assert_eq!(lookup("/sw.js").unwrap().header("cache-control"), Some("no-cache"));
        assert!(lookup("/style.css").unwrap().body.starts_with(b"/*"));
        assert!(lookup("/../Cargo.toml").is_none());
        assert!(lookup("/static/style.css").is_none());
    }
}
