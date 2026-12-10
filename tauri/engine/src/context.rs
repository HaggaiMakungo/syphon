//! The browser's sign-in for one download, ported from `DownloadRequestContext.cs`.
//! It is held in memory only: nothing here can be serialised, and `Debug` shows no values.

use reqwest::{header, RequestBuilder, Url};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub host_only: bool,
    /// Unix seconds.
    pub expires: Option<f64>,
}

#[derive(Clone)]
pub struct RequestContext {
    /// The link the sign-in belongs to; it is sent to this origin only.
    pub url: String,
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
    pub cookies: Vec<Cookie>,
}

impl std::fmt::Debug for Cookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cookie(..)")
    }
}

impl std::fmt::Debug for RequestContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RequestContext({} cookies)", self.cookies.len())
    }
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme() && a.host_str() == b.host_str() && a.port_or_known_default() == b.port_or_known_default()
}

impl RequestContext {
    fn covers(&self, target: &Url) -> bool {
        Url::parse(&self.url).is_ok_and(|scope| same_origin(&scope, target))
    }

    /// The `Cookie` header for `target`, empty when none applies.
    pub fn cookie_header(&self, target: &Url) -> String {
        if !self.covers(target) {
            return String::new();
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |t| t.as_secs() as f64);
        let path = target.path();
        let mut matching: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| !c.secure || target.scheme() == "https")
            .filter(|c| c.expires.is_none_or(|at| at > now))
            .filter(|c| path.strip_prefix(c.path.as_str()).is_some_and(|rest| rest.is_empty() || c.path.ends_with('/') || rest.starts_with('/')))
            .collect();
        matching.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        matching.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ")
    }

    /// Adds the headers one hop may carry; another origin gets none.
    pub(crate) fn apply(&self, mut request: RequestBuilder, target: &Url) -> (RequestBuilder, Option<&str>) {
        if !self.covers(target) {
            return (request, None);
        }
        let cookie = self.cookie_header(target);
        if let Some(mut value) = Some(cookie).filter(|c| !c.is_empty()).and_then(|c| header::HeaderValue::from_str(&c).ok()) {
            value.set_sensitive(true);
            request = request.header(header::COOKIE, value);
        }
        if let Some(referrer) = self.referrer.as_deref().and_then(|r| Url::parse(r).ok()) {
            // Never send an https address over http, and only the origin to another origin.
            if referrer.scheme() != "https" || target.scheme() == "https" {
                let mut sent = referrer.clone();
                sent.set_fragment(None);
                if !same_origin(&referrer, target) {
                    sent.set_path("/");
                    sent.set_query(None);
                }
                request = request.header(header::REFERER, sent.as_str());
            }
        }
        (request, self.user_agent.as_deref().filter(|a| !a.trim().is_empty()))
    }
}
