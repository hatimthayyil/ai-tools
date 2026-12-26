//! Who the server answers: the browser that opened the address `ai app` printed, and nobody else.
//!
//! The server listens on 127.0.0.1, which keeps other machines out but not the other programs and
//! users of this one, nor the pages of other sites open in the same browser. So each request passes
//! two checks before anything answers it:
//!
//! 1. [`own`]: it names this server as its host, which a site whose name was pointed at 127.0.0.1
//!    (DNS rebinding) does not, and no other page made it. A page of another port of 127.0.0.1 is
//!    another page too, though a browser counts it as the same *site*.
//! 2. [`signed_in`]: it brings the cookie that [`enter`] gives for the secret in that address. Only
//!    `enter` itself goes without.
//!
//! The secret and the cookie's value are drawn anew at each start and are only ever in memory. They
//! are two values, so that whoever is sent the cookie, as another server on 127.0.0.1 may be,
//! learns nothing that a link could carry.

use std::sync::Arc;

use anyhow::{Context, Result};
use axum::{
    extract::{Path, Request, State},
    http::{
        HeaderMap, HeaderName, HeaderValue, StatusCode, Uri,
        header::{
            CACHE_CONTROL, CONTENT_SECURITY_POLICY, COOKIE, HOST, LOCATION, ORIGIN,
            REFERRER_POLICY, SET_COOKIE, X_CONTENT_TYPE_OPTIONS,
        },
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use subtle::ConstantTimeEq;

use crate::file::hex;

/// The path that takes the secret, which follows it.
pub const ENTER: &str = "/enter/";

/// The headers of every answer, refusals too. The page may load this server's style sheet and
/// scripts, and ask it for more. It runs no script that stands in its HTML and makes none out of text,
/// loads nothing else, sends no form and stands in no other page's frame. No other page may load an
/// answer; the browser keeps none, guesses no type, and tells no one the address.
const HEADERS: [(HeaderName, HeaderValue); 5] = [
    (
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ),
    (
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    ),
    (CACHE_CONTROL, HeaderValue::from_static("no-store")),
    (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
    (REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
];

/// A value nobody can guess: random bytes of the system's generator, in hex. It has no `Debug`, so
/// that no message can print it by accident.
struct Secret(String);

impl Secret {
    fn new<const BYTES: usize>() -> Result<Secret> {
        let mut bytes = [0; BYTES];
        getrandom::fill(&mut bytes).context("Cannot make a secret.")?;
        Ok(Secret(hex(&bytes)))
    }

    /// Whether `given` is this secret, in a time that tells nothing of where they differ.
    fn is(&self, given: &[u8]) -> bool {
        self.0.as_bytes().ct_eq(given).into()
    }
}

/// What the server on one port lets in.
pub struct Guard {
    /// The `Host` of a request to it.
    host: String,
    /// Its secret: 128 bits, so that the address fits a line of 80 columns.
    secret: Secret,
    /// The name of its cookie. A browser sends the cookies of 127.0.0.1 to every port of it, so the
    /// name holds the port, and servers on two ports do not take each other's place.
    cookie: String,
    /// The value of its cookie.
    session: Secret,
}

impl Guard {
    /// The guard of the server on `port` of 127.0.0.1, with new secrets.
    pub fn new(port: u16) -> Result<Guard> {
        Ok(Guard {
            // A browser leaves out the port that is http's own.
            host: match port {
                80 => "127.0.0.1".into(),
                _ => format!("127.0.0.1:{port}"),
            },
            secret: Secret::new::<16>()?,
            cookie: format!("ai-app-{port}"),
            session: Secret::new::<32>()?,
        })
    }

    /// The address that lets a browser in.
    pub fn address(&self) -> String {
        format!("{}{ENTER}{}", self.origin(), self.secret.0)
    }

    /// The origin of its own pages, as a browser names it.
    fn origin(&self) -> String {
        format!("http://{}", self.host)
    }

    /// Whether the request for `uri` with `headers` is made to this server by its own page, by the
    /// user, or by a program that is no browser.
    fn is_own(&self, uri: &Uri, headers: &HeaderMap) -> bool {
        let all = |name: HeaderName, ok: &dyn Fn(&[u8]) -> bool| {
            headers.get_all(name).iter().all(|v| ok(v.as_bytes()))
        };
        // The host is in the request line instead when that holds a whole URL.
        let named = uri.authority().is_none_or(|a| a.as_str() == self.host);
        let host =
            headers.get_all(HOST).iter().count() == 1 && all(HOST, &|v| v == self.host.as_bytes());
        let origin = all(ORIGIN, &|v| v == self.origin().as_bytes());
        // `none` is what the user opened: typed, pasted, bookmarked, or given to the browser by
        // another program.
        let site = all(HeaderName::from_static("sec-fetch-site"), &|v| {
            v == b"same-origin" || v == b"none"
        });
        named && host && origin && site
    }

    /// Whether `headers` bring this server's cookie. Another server on 127.0.0.1 can set a cookie of
    /// the same name for a longer path, which the browser then sends first, so each is looked at.
    fn is_signed_in(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(COOKIE)
            .iter()
            .flat_map(|v| v.as_bytes().split(|&b| b == b';'))
            .filter_map(|c| {
                c.trim_ascii()
                    .strip_prefix(self.cookie.as_bytes())?
                    .strip_prefix(b"=")
            })
            .any(|value| self.session.is(value))
    }
}

/// Puts [`HEADERS`] on every answer.
pub async fn headed(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().extend(HEADERS);
    response
}

/// Refuses a request that is not this server's [own](Guard::is_own).
pub async fn own(State(guard): State<Arc<Guard>>, request: Request, next: Next) -> Response {
    if guard.is_own(request.uri(), request.headers()) {
        return next.run(request).await;
    }
    refuse(
        "Another page asked for this, or the address is not this server's own. Copy the address \
         that ai app printed into the browser's address bar.\n",
    )
}

/// Refuses a request without the cookie that [`enter`] gives.
pub async fn signed_in(State(guard): State<Arc<Guard>>, request: Request, next: Next) -> Response {
    if guard.is_signed_in(request.headers()) {
        return next.run(request).await;
    }
    refuse(NO_SECRET)
}

const NO_SECRET: &str = "This needs the secret that ai app printed when it started. Open the \
                         address it printed; an address from an earlier start no longer works.\n";

/// `GET /enter/<secret>`: gives the browser the cookie and sends it on to the page, whose address
/// holds no secret. No script can read the cookie, no page of another site can have it sent, and it
/// goes when the browser closes. It is not marked `Secure`, which is for https.
pub async fn enter(State(guard): State<Arc<Guard>>, Path(given): Path<String>) -> Response {
    if !guard.secret.is(given.as_bytes()) {
        return refuse(NO_SECRET);
    }
    let cookie = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Strict",
        guard.cookie, guard.session.0
    );
    (
        StatusCode::SEE_OTHER,
        [(SET_COOKIE, cookie), (LOCATION, "/".into())],
    )
        .into_response()
}

fn refuse(why: &'static str) -> Response {
    (StatusCode::FORBIDDEN, why).into_response()
}
