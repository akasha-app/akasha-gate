//! Whether a browser that comes was sent by a page of the site itself.
//!
//! Another page can make a browser ask anything of this computer, and a name of
//! somebody else's can lead to it. Neither can change what the browser says of
//! itself in `Origin` and `Host`.

use akasha_gate_connector::error::{GateError, Result};
use axum::http::header::{HOST, HeaderMap, ORIGIN};
use axum::http::request::Parts;
use axum::http::uri::Authority;
use url::Url;

/// Where the site is that Gate's paths are part of.
#[derive(Debug, Clone)]
pub struct Origin {
    url: Url,
    /// As a browser writes it.
    text: String,
    /// The page of the site where the person lets an AI in.
    grant_page: Url,
}

/// Names of this computer that nobody can point elsewhere.
pub(crate) const LOOPBACK: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

impl Origin {
    /// Takes an `https` origin, or an `http` one on `localhost`, and an address
    /// of the site, whole or from its `/` on.
    pub fn parse(origin: &str, grant_page: &str) -> Result<Self> {
        let url = Self::read(origin)?;
        let grant_page = within(&url, grant_page).ok_or(GateError::Configuration(
            "the grant page must be an address of the site, without a fragment",
        ))?;
        Ok(Self {
            text: url.origin().ascii_serialization(),
            url,
            grant_page,
        })
    }

    fn read(origin: &str) -> Result<Url> {
        Url::parse(origin)
            .ok()
            .filter(|url| match url.scheme() {
                "https" => url.has_host(),
                "http" => url.host_str() == Some("localhost"),
                _ => false,
            })
            .filter(|url| {
                url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && is_plain(url)
            })
            .ok_or(GateError::Configuration(
                "the origin must be an https one, or an http one on localhost",
            ))
    }

    /// An address of the site itself, given whole or from its `/` on.
    pub(crate) fn within(&self, address: &str) -> Result<String> {
        within(&self.url, address).map(Into::into).ok_or_else(|| {
            GateError::malformed("back must be an address of the site, without a fragment")
        })
    }

    /// As a browser writes it, and as Gate names itself to those it lets in.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// The address an AI calls, which its passes are for.
    pub(crate) fn resource(&self) -> String {
        format!("{}/mcp", self.text)
    }

    /// Whether this names it. How the scheme and the host are written makes no
    /// difference.
    pub(crate) fn is_resource(&self, named: &str) -> bool {
        !named.contains('#') && Url::parse(named).is_ok_and(|url| url.as_str() == self.resource())
    }

    /// Where the person is asked about the AI that asks under this id.
    pub(crate) fn asking(&self, id: &str) -> Result<String> {
        let mut page = self.grant_page.clone();
        page.query_pairs_mut().append_pair("id", id);
        Ok(page.into())
    }

    /// Whether a page of the site sent it, to the site by its own name.
    pub(crate) fn sent(&self, parts: &Parts) -> bool {
        self.is_named_in(parts, |_| false) && self.origins(&parts.headers) == Some(true)
    }

    /// Whether a program or a page of the site sent it. A program names no
    /// origin, and may call this computer by any name that is surely its own.
    pub(crate) fn lets_in(&self, parts: &Parts) -> bool {
        self.is_meant_by(parts) && self.origins(&parts.headers) != Some(false)
    }

    /// Whether it goes to this computer or the site by a name of theirs,
    /// whoever sent it.
    pub(crate) fn is_meant_by(&self, parts: &Parts) -> bool {
        let loopback = |host: &str| LOOPBACK.iter().any(|one| one.eq_ignore_ascii_case(host));
        self.is_named_in(parts, loopback)
    }

    /// Whether every origin named is this one. Nothing where none is.
    fn origins(&self, headers: &HeaderMap) -> Option<bool> {
        let named = headers.get_all(ORIGIN);
        let own = |one: &axum::http::HeaderValue| one.as_bytes() == self.text.as_bytes();
        named.iter().next().map(|_| named.iter().all(own))
    }

    fn is_named_in(&self, parts: &Parts, or: impl Fn(&str) -> bool) -> bool {
        let hosts = parts.headers.get_all(HOST).iter();
        let mut hosts: Vec<_> = hosts
            .map(|host| Authority::try_from(host.as_bytes()).ok())
            .collect();
        // Where HTTP/2 names it, and a request that goes through a proxy.
        hosts.extend(parts.uri.authority().cloned().map(Some));
        let own = |host: &Option<Authority>| {
            host.as_ref().is_some_and(|host| {
                let port = host.port_u16().or(match self.url.scheme() {
                    "https" => Some(443),
                    _ => Some(80),
                });
                let same = self.url.host_str().is_some_and(|own| {
                    own.eq_ignore_ascii_case(host.host())
                        && self.url.port_or_known_default() == port
                });
                !host.as_str().contains('@') && (same || or(host.host()))
            })
        };
        !hosts.is_empty() && hosts.iter().all(own)
    }
}

/// An address of the site `of` itself, without a fragment.
fn within(of: &Url, address: &str) -> Option<Url> {
    of.join(address)
        .ok()
        .filter(|url| url.origin() == of.origin())
        .filter(|url| url.fragment().is_none() && is_plain(url))
}

fn is_plain(url: &Url) -> bool {
    url.username().is_empty() && url.password().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    #[test]
    fn a_site_is_encrypted_or_on_this_computer() {
        for right in [
            "https://akasha.example",
            "https://akasha.example/",
            "https://akasha.example:8443",
            "http://localhost:4173",
        ] {
            assert!(Origin::parse(right, "/allow").is_ok(), "{right}");
        }
        for wrong in [
            "",
            "akasha.example",
            "http://akasha.example",
            "http://localhost.akasha.example",
            "http://127.0.0.1:4173",
            "https://akasha.example/desk",
            "https://akasha.example?a=b",
            "https://rin@akasha.example",
            "ftp://localhost",
        ] {
            assert!(Origin::parse(wrong, "/allow").is_err(), "{wrong}");
        }
        for right in ["/allow", "/desk?at=allow", "https://akasha.example/allow"] {
            assert!(
                Origin::parse("https://akasha.example", right).is_ok(),
                "{right}"
            );
        }
        for wrong in [
            "https://evil.example/",
            "//evil.example",
            "/allow#here",
            "http://akasha.example/",
        ] {
            assert!(
                Origin::parse("https://akasha.example", wrong).is_err(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_published_site_goes_by_its_name_and_a_program_beside_it_by_this_computers() {
        let site = Origin::parse("https://akasha.example", "/allow").unwrap();
        for (host, program, page) in [
            ("akasha.example", true, true),
            ("Akasha.Example:443", true, true),
            ("127.0.0.1:4173", true, false),
            ("[::1]:4173", true, false),
            ("akasha.example:80", false, false),
            ("evil.example", false, false),
        ] {
            let request = Request::builder().header(HOST, host);
            let (parts, ()) = request.body(()).unwrap().into_parts();
            assert_eq!(site.lets_in(&parts), program, "{host}");
            let request = Request::builder().header(HOST, host);
            let request = request.header(ORIGIN, "https://akasha.example");
            let (parts, ()) = request.body(()).unwrap().into_parts();
            assert_eq!(site.sent(&parts), page, "{host}");
        }
        // One name that is right does not make up for another.
        let request = Request::builder()
            .header(HOST, "akasha.example")
            .header(HOST, "evil.example");
        let (parts, ()) = request.body(()).unwrap().into_parts();
        assert!(!site.lets_in(&parts));
        let request = Request::builder()
            .uri("https://evil.example/mcp")
            .header(HOST, "akasha.example");
        let (parts, ()) = request.body(()).unwrap().into_parts();
        assert!(!site.lets_in(&parts));
    }
}
