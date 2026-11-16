//! Limits on the routes anyone can reach before signing in: signing in, registering, and asking
//! what an invitation code is for.
//!
//! Without them a password can be guessed as fast as the server can hash, and every guess costs
//! an Argon2 run (so it is also a cheap way to use up the machine). The limits are token buckets
//! in memory, like the webhook limiter's: per process, so they do not hold across several server
//! processes (the server runs one).
//!
//! - Signing in is limited per address and per username, and a sign-in that succeeds gives its
//!   tokens back, so people who get their password right are never slowed by a neighbour's typos.
//!   The username limit is what stops a guesser who spreads attempts over many addresses.
//! - Registering and previewing a code are limited per address.
//!
//! Where an address comes from is [`ClientAddr`]. Behind a proxy every request arrives from the
//! proxy, so one bucket would be shared by everyone; `LAZY_TRUSTED_PROXY` says to read the address
//! the proxy appended to `X-Forwarded-For` instead.

use std::collections::HashMap;
use std::convert::Infallible;
use std::hash::Hash;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::header::RETRY_AFTER;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use lazy_protocol::ErrorCode;

use crate::app::AppState;
use crate::error::AppError;

/// A token bucket's shape: `burst` attempts at once, then one more every `refill_every`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub burst: u32,
    pub refill_every: Duration,
}

/// The limits on the routes before sign-in. [`AuthLimits::OFF`] (what a library user and the
/// tests get by default) limits nothing; the server binary runs with [`AuthLimits::DEFAULT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthLimits {
    pub login_per_address: Option<Rate>,
    pub login_per_username: Option<Rate>,
    pub register_per_address: Option<Rate>,
    pub preview_per_address: Option<Rate>,
    /// The sign-in screen's logos, which anyone may fetch while the owners show them (D54).
    pub logo_per_address: Option<Rate>,
    /// Invitation emails one signed-in person may send (D52); keeps the server from being used
    /// to mail strangers.
    pub invite_email_per_user: Option<Rate>,
}

impl AuthLimits {
    pub const OFF: AuthLimits = AuthLimits {
        login_per_address: None,
        login_per_username: None,
        register_per_address: None,
        preview_per_address: None,
        logo_per_address: None,
        invite_email_per_user: None,
    };

    /// Ten wrong passwords from one address, then one more every six seconds; five against one
    /// username, then one every thirty; twenty registrations from one address (an office signing
    /// up at once), then one every fifteen seconds; thirty code checks, then one every two.
    pub const DEFAULT: AuthLimits = AuthLimits {
        login_per_address: Some(Rate {
            burst: 10,
            refill_every: Duration::from_secs(6),
        }),
        login_per_username: Some(Rate {
            burst: 5,
            refill_every: Duration::from_secs(30),
        }),
        register_per_address: Some(Rate {
            burst: 20,
            refill_every: Duration::from_secs(15),
        }),
        preview_per_address: Some(Rate {
            burst: 30,
            refill_every: Duration::from_secs(2),
        }),
        // Sixty logo fetches (two per page load), then one every second.
        logo_per_address: Some(Rate {
            burst: 60,
            refill_every: Duration::from_secs(1),
        }),
        // Twenty invitation emails at once (a team onboarding), then one every thirty seconds.
        invite_email_per_user: Some(Rate {
            burst: 20,
            refill_every: Duration::from_secs(30),
        }),
    };
}

impl Default for AuthLimits {
    fn default() -> Self {
        Self::OFF
    }
}

/// Most buckets one limiter keeps. A guesser who rotates addresses or usernames cannot grow the
/// map past this: full buckets (people who have been quiet) go first, then the stalest.
const MAX_BUCKETS: usize = 20_000;

struct Bucket {
    tokens: f64,
    updated: Instant,
}

/// One token-bucket limiter over keys of type `K`. With no [`Rate`] it never refuses.
struct Limiter<K> {
    rate: Option<Rate>,
    buckets: Mutex<HashMap<K, Bucket>>,
}

impl<K: Hash + Eq + Clone> Limiter<K> {
    fn new(rate: Option<Rate>) -> Self {
        Self {
            rate,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    fn refilled(rate: Rate, bucket: &Bucket, now: Instant) -> f64 {
        let elapsed = now.saturating_duration_since(bucket.updated);
        let gained = elapsed.as_secs_f64() / rate.refill_every.as_secs_f64().max(1e-9);
        (bucket.tokens + gained).min(f64::from(rate.burst))
    }

    /// Takes a token for `key`, or says how long until there is one.
    fn take(&self, key: &K, now: Instant) -> Result<(), Duration> {
        let Some(rate) = self.rate else {
            return Ok(());
        };
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if buckets.len() >= MAX_BUCKETS && !buckets.contains_key(key) {
            let full = f64::from(rate.burst);
            buckets.retain(|_, bucket| Self::refilled(rate, bucket, now) < full);
            if buckets.len() >= MAX_BUCKETS {
                // Everyone left is in the middle of a run of attempts: drop the stalest tenth.
                let mut updated: Vec<Instant> = buckets.values().map(|b| b.updated).collect();
                updated.sort_unstable();
                let cutoff = updated[updated.len() / 10];
                buckets.retain(|_, bucket| bucket.updated > cutoff);
            }
        }
        let bucket = buckets.entry(key.clone()).or_insert(Bucket {
            tokens: f64::from(rate.burst),
            updated: now,
        });
        let tokens = Self::refilled(rate, bucket, now);
        bucket.updated = now;
        if tokens >= 1.0 {
            bucket.tokens = tokens - 1.0;
            Ok(())
        } else {
            bucket.tokens = tokens;
            Err(rate.refill_every.mul_f64(1.0 - tokens))
        }
    }

    /// Gives back a token `take` took, for an attempt that turned out to be a good one.
    fn refund(&self, key: &K, now: Instant) {
        let Some(rate) = self.rate else { return };
        let mut buckets = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(bucket) = buckets.get_mut(key) {
            let tokens = Self::refilled(rate, bucket, now);
            bucket.tokens = (tokens + 1.0).min(f64::from(rate.burst));
            bucket.updated = now;
        }
    }
}

/// The limiters the pre-sign-in routes share.
pub struct AuthThrottle {
    login_address: Limiter<IpAddr>,
    login_username: Limiter<String>,
    register_address: Limiter<IpAddr>,
    preview_address: Limiter<IpAddr>,
    logo_address: Limiter<IpAddr>,
    invite_email_user: Limiter<uuid::Uuid>,
}

/// What a person who is out of attempts is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait(pub Duration);

impl AuthThrottle {
    pub fn new(limits: AuthLimits) -> Self {
        Self {
            login_address: Limiter::new(limits.login_per_address),
            login_username: Limiter::new(limits.login_per_username),
            register_address: Limiter::new(limits.register_per_address),
            preview_address: Limiter::new(limits.preview_per_address),
            logo_address: Limiter::new(limits.logo_per_address),
            invite_email_user: Limiter::new(limits.invite_email_per_user),
        }
    }

    /// Counts a sign-in attempt against the address and the username, before the password is
    /// checked. If either is out, neither is used (the one that had a token gets it back).
    pub fn login_attempt(&self, address: IpAddr, username: &str) -> Result<(), Wait> {
        self.login_attempt_at(address, username, Instant::now())
    }

    fn login_attempt_at(&self, address: IpAddr, username: &str, now: Instant) -> Result<(), Wait> {
        let address = bucket_address(address);
        let username = username.to_lowercase();
        self.login_address.take(&address, now).map_err(Wait)?;
        if let Err(wait) = self.login_username.take(&username, now) {
            self.login_address.refund(&address, now);
            return Err(Wait(wait));
        }
        Ok(())
    }

    /// A sign-in that worked: its attempt does not count.
    pub fn login_succeeded(&self, address: IpAddr, username: &str) {
        let now = Instant::now();
        self.login_address.refund(&bucket_address(address), now);
        self.login_username.refund(&username.to_lowercase(), now);
    }

    pub fn register_attempt(&self, address: IpAddr) -> Result<(), Wait> {
        self.register_address
            .take(&bucket_address(address), Instant::now())
            .map_err(Wait)
    }

    pub fn invite_email_attempt(&self, user: uuid::Uuid) -> Result<(), Wait> {
        self.invite_email_user
            .take(&user, Instant::now())
            .map_err(Wait)
    }

    pub fn logo_attempt(&self, address: IpAddr) -> Result<(), Wait> {
        self.logo_address
            .take(&bucket_address(address), Instant::now())
            .map_err(Wait)
    }

    pub fn preview_attempt(&self, address: IpAddr) -> Result<(), Wait> {
        self.preview_address
            .take(&bucket_address(address), Instant::now())
            .map_err(Wait)
    }
}

/// The address an attempt is counted under. An IPv6 network hands a person a whole /64, so
/// counting single addresses would let one machine rotate through billions; an IPv4-mapped IPv6
/// address is the IPv4 address it wraps.
fn bucket_address(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let mut segments = v6.segments();
                segments[4..].fill(0);
                IpAddr::V6(segments.into())
            }
        },
    }
}

/// Signs in, counting the attempt first; a sign-in that works does not count.
pub async fn limited_login(
    state: &AppState,
    address: IpAddr,
    request: lazy_protocol::LoginRequest,
) -> Result<lazy_protocol::SessionResponse, Gated> {
    let throttle = &state.integrations.throttle;
    let username = request.username.as_str().to_owned();
    throttle.login_attempt(address, &username)?;
    let session = crate::accounts::login(state, request).await?;
    throttle.login_succeeded(address, &username);
    Ok(session)
}

/// A refusal that is either an ordinary error or "too many attempts", which carries `Retry-After`.
pub enum Gated {
    Refused(AppError),
    TooMany(Wait),
}

impl From<AppError> for Gated {
    fn from(error: AppError) -> Self {
        Self::Refused(error)
    }
}

impl From<Wait> for Gated {
    fn from(wait: Wait) -> Self {
        Self::TooMany(wait)
    }
}

impl IntoResponse for Gated {
    fn into_response(self) -> Response {
        match self {
            Self::Refused(error) => error.into_response(),
            Self::TooMany(Wait(wait)) => {
                // Whole seconds, rounded up, never zero.
                let seconds = (wait.as_secs() + u64::from(wait.subsec_nanos() > 0)).max(1);
                let mut response = AppError::new(
                    ErrorCode::RateLimited,
                    format!("Too many tries. Try again in {seconds} seconds."),
                )
                .into_response();
                if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                    response.headers_mut().insert(RETRY_AFTER, value);
                }
                response
            }
        }
    }
}

/// The address a request came from: the connection's, or, when the server is told it sits behind
/// a proxy it trusts, the last address in `X-Forwarded-For` (the one the proxy added; the entries
/// before it are whatever the client claimed). With neither, every request counts as one address.
pub struct ClientAddr(pub IpAddr);

impl FromRequestParts<AppState> for ClientAddr {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| address.ip());
        let forwarded = state
            .integrations
            .trusted_proxy
            .then(|| forwarded_for(&parts.headers))
            .flatten();
        Ok(Self(
            forwarded
                .or(peer)
                .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
        ))
    }
}

/// The last address in the `X-Forwarded-For` headers, if it is one.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .rfind(|entry| !entry.is_empty())?;
    let unbracketed = last.trim_start_matches('[').trim_end_matches(']');
    unbracketed
        .parse::<IpAddr>()
        .ok()
        .or_else(|| last.parse::<SocketAddr>().ok().map(|socket| socket.ip()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn throttle(login: Rate, username: Rate) -> AuthThrottle {
        AuthThrottle::new(AuthLimits {
            login_per_address: Some(login),
            login_per_username: Some(username),
            ..AuthLimits::OFF
        })
    }

    const FEW: Rate = Rate {
        burst: 3,
        refill_every: Duration::from_secs(10),
    };

    #[test]
    fn wrong_passwords_run_out_and_the_wait_is_the_time_to_a_token() {
        let t = throttle(FEW, Rate { burst: 100, ..FEW });
        let now = Instant::now();
        for _ in 0..3 {
            assert!(t.login_attempt_at(ip("203.0.113.5"), "ada", now).is_ok());
        }
        let Wait(wait) = t
            .login_attempt_at(ip("203.0.113.5"), "ada", now)
            .unwrap_err();
        assert_eq!(wait, Duration::from_secs(10));
        // Ten seconds on, there is one more.
        let later = now + Duration::from_secs(10);
        assert!(t.login_attempt_at(ip("203.0.113.5"), "ada", later).is_ok());
        assert!(t.login_attempt_at(ip("203.0.113.5"), "ada", later).is_err());
    }

    #[test]
    fn one_username_is_limited_across_addresses() {
        let t = throttle(Rate { burst: 100, ..FEW }, FEW);
        let now = Instant::now();
        for n in 0..3 {
            let address = ip(&format!("203.0.113.{n}"));
            assert!(t.login_attempt_at(address, "Ada", now).is_ok());
        }
        // A fourth address, the same person's name in other capitals: still the same bucket.
        assert!(t.login_attempt_at(ip("203.0.113.9"), "ADA", now).is_err());
        // Another name from that address is fine.
        assert!(t.login_attempt_at(ip("203.0.113.9"), "bob", now).is_ok());
    }

    #[test]
    fn a_refusal_by_username_does_not_use_up_the_address() {
        let t = throttle(FEW, Rate { burst: 1, ..FEW });
        let now = Instant::now();
        assert!(t.login_attempt_at(ip("203.0.113.5"), "ada", now).is_ok());
        for _ in 0..10 {
            assert!(t.login_attempt_at(ip("203.0.113.5"), "ada", now).is_err());
        }
        // Two tokens of the address are left for other names.
        assert!(t.login_attempt_at(ip("203.0.113.5"), "bob", now).is_ok());
        assert!(t.login_attempt_at(ip("203.0.113.5"), "cy", now).is_ok());
    }

    #[test]
    fn a_good_sign_in_gives_its_attempt_back() {
        let t = throttle(FEW, FEW);
        let now = Instant::now();
        for _ in 0..50 {
            assert!(t.login_attempt_at(ip("203.0.113.5"), "ada", now).is_ok());
            t.login_succeeded(ip("203.0.113.5"), "ada");
        }
    }

    #[test]
    fn an_ipv6_network_is_one_address_and_a_mapped_address_is_its_ipv4() {
        assert_eq!(
            bucket_address(ip("2001:db8:1:2:aaaa:bbbb:cccc:dddd")),
            bucket_address(ip("2001:db8:1:2::1"))
        );
        assert_ne!(
            bucket_address(ip("2001:db8:1:2::1")),
            bucket_address(ip("2001:db8:1:3::1"))
        );
        assert_eq!(bucket_address(ip("::ffff:203.0.113.5")), ip("203.0.113.5"));
    }

    #[test]
    fn limits_that_are_off_never_refuse() {
        let t = AuthThrottle::new(AuthLimits::OFF);
        for _ in 0..1000 {
            assert!(t.login_attempt(ip("203.0.113.5"), "ada").is_ok());
            assert!(t.register_attempt(ip("203.0.113.5")).is_ok());
            assert!(t.preview_attempt(ip("203.0.113.5")).is_ok());
        }
    }

    #[test]
    fn rotating_names_cannot_grow_the_map_without_bound() {
        let limiter: Limiter<u32> = Limiter::new(Some(FEW));
        let now = Instant::now();
        for key in 0..(MAX_BUCKETS as u32 * 2) {
            let _ = limiter.take(&key, now);
        }
        assert!(limiter.buckets.lock().unwrap().len() <= MAX_BUCKETS);
    }

    #[test]
    fn the_proxy_added_address_is_the_last_one() {
        let mut headers = HeaderMap::new();
        headers.append(
            "x-forwarded-for",
            HeaderValue::from_static("6.6.6.6, 198.51.100.7"),
        );
        assert_eq!(forwarded_for(&headers), Some(ip("198.51.100.7")));
        let mut headers = HeaderMap::new();
        headers.append("x-forwarded-for", HeaderValue::from_static("6.6.6.6"));
        headers.append("x-forwarded-for", HeaderValue::from_static("[2001:db8::7]"));
        assert_eq!(forwarded_for(&headers), Some(ip("2001:db8::7")));
        let mut headers = HeaderMap::new();
        headers.append(
            "x-forwarded-for",
            HeaderValue::from_static("not an address"),
        );
        assert_eq!(forwarded_for(&headers), None);
        assert_eq!(forwarded_for(&HeaderMap::new()), None);
    }
}
