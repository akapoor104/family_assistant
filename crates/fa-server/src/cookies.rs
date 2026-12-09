//! The two cookies the server sets, and reading them back.
//!
//! - The session cookie holds the opaque session token. Over HTTPS it is named
//!   `__Host-fa_session`, which the browser accepts only with `Secure`,
//!   `Path=/` and no `Domain`, so a sibling host cannot plant one.
//! - The login cookie holds the OpenID Connect `state` between leaving for
//!   Google and coming back, binding the callback to the browser that started
//!   it. It is limited to `/auth/google` and lives ten minutes.
//!
//! Both are `HttpOnly` and `SameSite=Lax`: Lax (not Strict) so they are sent
//! on the top-level redirect back from Google.
//!
//! - The device cookie (`__Host-fa_device` over HTTPS) holds the opaque token
//!   of an enrolled device. It lives as long as browsers allow, is `HttpOnly`
//!   and `SameSite=Strict` (it is only ever needed by the app's own pages),
//!   and `Secure` over HTTPS.

use axum::http::{HeaderMap, HeaderValue, header};

pub(crate) const LOGIN_TTL_SECS: i64 = 600;

pub(crate) fn session_name(secure: bool) -> &'static str {
    if secure {
        "__Host-fa_session"
    } else {
        "fa_session"
    }
}

pub(crate) fn login_name(secure: bool) -> &'static str {
    if secure {
        "__Secure-fa_login"
    } else {
        "fa_login"
    }
}

fn build(name: &str, value: &str, path: &str, max_age: i64, secure: bool) -> HeaderValue {
    build_with(name, value, path, max_age, "Lax", secure)
}

fn build_with(
    name: &str,
    value: &str,
    path: &str,
    max_age: i64,
    same_site: &str,
    secure: bool,
) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    let text = format!(
        "{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite={same_site}{secure}"
    );
    // Values are base64url and names are fixed, so this cannot fail.
    HeaderValue::from_str(&text).unwrap_or_else(|_| HeaderValue::from_static(""))
}

pub(crate) fn device_name(secure: bool) -> &'static str {
    if secure {
        "__Host-fa_device"
    } else {
        "fa_device"
    }
}

pub(crate) fn set_device(token: &str, max_age: i64, secure: bool) -> HeaderValue {
    build_with(device_name(secure), token, "/", max_age, "Strict", secure)
}

pub(crate) fn set_session(token: &str, max_age: i64, secure: bool) -> HeaderValue {
    build(session_name(secure), token, "/", max_age, secure)
}

pub(crate) fn clear_session(secure: bool) -> HeaderValue {
    build(session_name(secure), "", "/", 0, secure)
}

pub(crate) fn set_login(state: &str, secure: bool) -> HeaderValue {
    build(
        login_name(secure),
        state,
        "/auth/google",
        LOGIN_TTL_SECS,
        secure,
    )
}

pub(crate) fn clear_login(secure: bool) -> HeaderValue {
    build(login_name(secure), "", "/auth/google", 0, secure)
}

/// The value of cookie `name` in the request, if present and non-empty.
pub(crate) fn get(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// The hub display cookie (`__Host-fa_hub` over HTTPS): the opaque token of a
/// hub display (WP-6.2). Same attributes as the device cookie. Only the hub
/// routes read it; no other route looks at it, so it is no session.
pub(crate) fn hub_name(secure: bool) -> &'static str {
    if secure { "__Host-fa_hub" } else { "fa_hub" }
}

pub(crate) fn set_hub(token: &str, max_age: i64, secure: bool) -> HeaderValue {
    build_with(hub_name(secure), token, "/", max_age, "Strict", secure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_attributes() {
        let c = set_session("abc", 60, true);
        assert_eq!(
            c.to_str().unwrap(),
            "__Host-fa_session=abc; Path=/; Max-Age=60; HttpOnly; SameSite=Lax; Secure"
        );
        let c = set_login("st", false);
        assert_eq!(
            c.to_str().unwrap(),
            "fa_login=st; Path=/auth/google; Max-Age=600; HttpOnly; SameSite=Lax"
        );
        assert!(clear_session(false).to_str().unwrap().contains("Max-Age=0"));
        assert_eq!(
            set_device("dev", 60, true).to_str().unwrap(),
            "__Host-fa_device=dev; Path=/; Max-Age=60; HttpOnly; SameSite=Strict; Secure"
        );
        assert_eq!(
            set_device("dev", 60, false).to_str().unwrap(),
            "fa_device=dev; Path=/; Max-Age=60; HttpOnly; SameSite=Strict"
        );
    }

    #[test]
    fn reads_cookie_among_others() {
        let mut h = HeaderMap::new();
        h.append(
            header::COOKIE,
            HeaderValue::from_static("a=1; fa_session=tok"),
        );
        h.append(header::COOKIE, HeaderValue::from_static("fa_login=st"));
        assert_eq!(get(&h, "fa_session").as_deref(), Some("tok"));
        assert_eq!(get(&h, "fa_login").as_deref(), Some("st"));
        assert_eq!(get(&h, "missing"), None);
        h.insert(header::COOKIE, HeaderValue::from_static("fa_session="));
        assert_eq!(get(&h, "fa_session"), None);
    }
}
