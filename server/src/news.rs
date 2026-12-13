//! The news the game shows after sign-in.
//!
//! The lobby's online settings (news item 8) carry `NEWS_URL` and
//! `NEWS_DATE`; when its news screen opens the game fetches that URL over
//! HTTP (0x00668C10, ProtoHttp) and shows the text between the markers `%}`
//! and `%{` of the page (0x006674F0: a UTF-8 byte order mark after `%}` and
//! leading newlines are skipped, the rest is copied as UTF-8 into the
//! `NEWS_TEXT` UI event). The page is served by the server's small HTTP
//! service, next to the QoS paths (crate::qos::net), which is reachable both
//! directly and through the TLS tunnel.

use std::fmt;
use std::net::Ipv4Addr;

/// The path of the news page.
pub const NEWS_PATH: &str = "/news";
/// Longest news text: well under the game's download buffer.
pub const MAX_NEWS_LEN: usize = 1024;
/// Where the text starts and ends on the page (0x006674F0).
const START_MARK: &str = "%}";
const END_MARK: &str = "%{";

/// Where the game finds the news, and how new it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewsLink {
    address: Ipv4Addr,
    port: u16,
    date: u64,
}

impl NewsLink {
    /// The page at `address`:`port` (the server's HTTP service), dated
    /// `date` (Unix seconds; the game only compares it with `LAST`).
    pub fn new(address: Ipv4Addr, port: u16, date: u64) -> Self {
        Self { address, port, date }
    }

    /// `NEWS_URL`. The game uses it as a printf format: it holds no `%`.
    pub fn url(&self) -> String {
        format!("http://{}:{}{NEWS_PATH}", self.address, self.port)
    }

    /// `NEWS_DATE`.
    pub fn date(&self) -> u64 {
        self.date
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum NewsError {
    Empty,
    TooLong,
    /// Control characters, or one of the page's markers.
    BadText,
}

impl fmt::Display for NewsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NewsError::Empty => write!(f, "news text is empty"),
            NewsError::TooLong => write!(f, "news text is longer than {MAX_NEWS_LEN} bytes"),
            NewsError::BadText => {
                write!(f, "news text holds control characters or the markers {START_MARK:?}/{END_MARK:?}")
            }
        }
    }
}

impl std::error::Error for NewsError {}

/// The news text, checked once when the server starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct News(String);

impl News {
    pub fn new(text: &str) -> Result<Self, NewsError> {
        if text.trim().is_empty() {
            return Err(NewsError::Empty);
        }
        if text.len() > MAX_NEWS_LEN {
            return Err(NewsError::TooLong);
        }
        if text.chars().any(|c| c.is_control() && c != '\n') || text.contains(START_MARK) || text.contains(END_MARK) {
            return Err(NewsError::BadText);
        }
        Ok(Self(text.to_owned()))
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    /// The page body the game reads the text from.
    pub fn page(&self) -> String {
        format!("{START_MARK}{}{END_MARK}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_wraps_the_text_in_the_markers() {
        let news = News::new("communism will win").unwrap();
        assert_eq!(news.page(), "%}communism will win%{");
        assert_eq!(news.text(), "communism will win");
    }

    #[test]
    fn rejects_text_the_game_would_cut_or_show_wrongly() {
        assert_eq!(News::new(" "), Err(NewsError::Empty));
        assert_eq!(News::new(&"a".repeat(MAX_NEWS_LEN + 1)), Err(NewsError::TooLong));
        for bad in ["a%{b", "a%}b", "bell\x07"] {
            assert_eq!(News::new(bad), Err(NewsError::BadText), "{bad:?}");
        }
        assert!(News::new("two\nlines").is_ok());
    }

    #[test]
    fn url_has_no_format_characters() {
        let link = NewsLink::new(Ipv4Addr::new(203, 0, 113, 7), 17552, 5);
        assert_eq!(link.url(), "http://203.0.113.7:17552/news");
        assert!(!link.url().contains('%'));
        assert_eq!(link.date(), 5);
    }
}
