//! Text and links: what may be said about them before they are accepted.

use crate::endpoint::{clean_label, is_unsafe_char};

/// The longest text that is sent. It fits through Bluetooth, without a Wi-Fi network for it.
pub const MAX_TEXT_BYTES: usize = 100 << 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextInfo {
    /// The whole text is one web address.
    pub link: bool,
    /// The address's website, or how long the text is. From other apps it can be how the text starts.
    pub title: String,
    /// In bytes.
    pub size: u64,
}

impl TextInfo {
    /// Says nothing of what the text holds, which is often a password: the title can be read
    /// before anyone has compared the codes.
    pub fn of(text: &str) -> Self {
        let site = site(text);
        Self {
            link: site.is_some(),
            title: site.unwrap_or_else(|| match text.chars().count() {
                1 => "1 character".into(),
                n => format!("{n} characters"),
            }),
            size: text.len() as u64,
        }
    }
}

/// The title for a link that another device announced. Phones send how its address starts.
pub(crate) fn link_title(title: &str) -> String {
    site(title).unwrap_or_else(|| clean_label(title))
}

/// The website a browser would open, if the text is a web address and nothing else.
fn site(text: &str) -> Option<String> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        || text.chars().any(|c| c.is_whitespace() || is_unsafe_char(c))
    {
        return None;
    }
    // Browsers read a backslash as a slash here.
    let place = rest.split(['/', '\\', '?', '#']).next()?;
    // What comes before the @ only looks like the website.
    let place = place.rsplit('@').next()?;
    let host = match place.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => place,
    };
    let host = clean_label(host);
    (!host.is_empty()).then(|| host.to_lowercase())
}
