//! One request to a provider, and the retry a judge declares.
//!
//! A judge never retries on its own initiative: a silently retried failure
//! is a resampled trial. It retries only as it declares, only a failed
//! delivery, and only where trying again could help:
//!
//! | Failure | Retried |
//! |---|---|
//! | HTTP 429 | yes |
//! | HTTP 5xx | yes |
//! | any other 4xx | no: a rejection |
//! | a timeout, this framework's own deadline included | yes |
//! | connection refused; another I/O error | yes |
//! | unknown host | no |
//!
//! An answer that arrived is never asked for again, whatever it holds. A
//! retry resends the identical request. A `Retry-After` header on a 429 or
//! a 5xx is honoured when it is longer than the declared delay.

use std::io;
use std::thread;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::judging::{DeliveryCause, Undelivered};

const TOO_MANY_REQUESTS: u16 = 429;
const GATEWAY_TIMEOUT: u16 = 504;
const DETAIL_LIMIT: usize = 2000;

/// A judge's declared retry policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RetryPolicy {
    /// Requests in all, the first included; at least 1.
    pub(super) attempts: u32,
    /// The fixed wait between attempts.
    pub(super) delay: Duration,
}

/// One attempt that delivered nothing usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// A failed delivery, or an answer that cannot be used.
    Undelivered {
        undelivered: Undelivered,
        retryable: bool,
        retry_after: Option<Duration>,
    },
    /// The provider rejected the request: a 4xx other than 429.
    Rejected { status: u16, detail: String },
}

impl Failed {
    fn delivery(cause: DeliveryCause, message: String, retryable: bool) -> Self {
        Self::Undelivered {
            undelivered: Undelivered::delivery(cause, message),
            retryable,
            retry_after: None,
        }
    }
}

/// Makes the call, again as the policy allows, and says how many attempts
/// it took.
pub(super) fn with_retry<T>(
    policy: Option<RetryPolicy>,
    mut attempt: impl FnMut() -> Result<T, Failed>,
) -> (Result<T, Failed>, u32) {
    let allowed = policy.map_or(1, |policy| policy.attempts);
    let mut made = 0;
    loop {
        made += 1;
        let failed = match attempt() {
            Ok(value) => return (Ok(value), made),
            Err(failed) => failed,
        };
        let (retryable, asked) = match &failed {
            Failed::Undelivered {
                retryable,
                retry_after,
                ..
            } => (*retryable, *retry_after),
            Failed::Rejected { .. } => (false, None),
        };
        if !retryable || made >= allowed {
            return (Err(failed), made);
        }
        let declared = policy.map_or(Duration::ZERO, |policy| policy.delay);
        let wait = asked.map_or(declared, |asked| asked.max(declared));
        if !wait.is_zero() {
            thread::sleep(wait);
        }
    }
}

/// One request and the reading of its body as JSON.
pub(super) fn post(
    agent: &ureq::Agent,
    endpoint: &str,
    headers: &[(&'static str, String)],
    body: &str,
    deadline: Duration,
) -> Result<Value, Failed> {
    let text = post_text(agent, endpoint, headers, body, deadline)?;
    // A body that arrived is a delivered answer: never asked for again.
    serde_json::from_str(&text).map_err(|error| {
        Failed::delivery(
            DeliveryCause::UnusableResponse,
            format!("the provider at {endpoint} answered with a body that is not JSON: {error}"),
            false,
        )
    })
}

pub(super) fn post_text(
    agent: &ureq::Agent,
    endpoint: &str,
    headers: &[(&'static str, String)],
    body: &str,
    deadline: Duration,
) -> Result<String, Failed> {
    let mut request = agent.post(endpoint);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    match request.send_string(body) {
        Ok(response) => response
            .into_string()
            .map_err(|e| failed_io(&e, endpoint, deadline)),
        Err(ureq::Error::Status(status, response)) => {
            Err(failed_status(status, response, endpoint))
        }
        Err(ureq::Error::Transport(transport)) => {
            Err(failed_transport(&transport, endpoint, deadline))
        }
    }
}

fn failed_status(status: u16, response: ureq::Response, endpoint: &str) -> Failed {
    let asked = response
        .header("Retry-After")
        .and_then(|header| retry_after(header, SystemTime::now()));
    let mut detail = response.into_string().unwrap_or_default();
    truncate(&mut detail, DETAIL_LIMIT);
    let said = if detail.is_empty() {
        String::new()
    } else {
        format!(": {}", detail.chars().take(200).collect::<String>())
    };
    let cause = match status {
        TOO_MANY_REQUESTS => DeliveryCause::RateLimited,
        GATEWAY_TIMEOUT => DeliveryCause::PeerTimeout,
        500.. => DeliveryCause::ServerError,
        _ => return Failed::Rejected { status, detail },
    };
    Failed::Undelivered {
        undelivered: Undelivered::delivery(
            cause,
            format!("the provider at {endpoint} answered HTTP {status}{said}"),
        )
        .with_status(status),
        retryable: true,
        retry_after: asked,
    }
}

fn failed_transport(transport: &ureq::Transport, endpoint: &str, deadline: Duration) -> Failed {
    if is_timeout(transport) {
        return deadline_elapsed(endpoint, deadline);
    }
    // A host that does not resolve will not resolve on the next attempt.
    let retryable = matches!(
        transport.kind(),
        ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Io
    );
    Failed::delivery(
        DeliveryCause::Unreachable,
        format!("the provider at {endpoint} could not be reached: {transport}"),
        retryable,
    )
}

fn failed_io(error: &io::Error, endpoint: &str, deadline: Duration) -> Failed {
    if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        return deadline_elapsed(endpoint, deadline);
    }
    Failed::delivery(
        DeliveryCause::Unreachable,
        format!("the connection to {endpoint} broke while the answer was read: {error}"),
        true,
    )
}

fn deadline_elapsed(endpoint: &str, deadline: Duration) -> Failed {
    Failed::delivery(
        DeliveryCause::ClientDeadline,
        format!(
            "the provider at {endpoint} did not answer within the {}ms deadline",
            deadline.as_millis()
        ),
        true,
    )
}

/// Whether a transport failure is a timeout: an I/O error of that kind
/// somewhere in its chain of causes.
fn is_timeout(transport: &ureq::Transport) -> bool {
    let mut source = std::error::Error::source(transport);
    while let Some(error) = source {
        if let Some(io_error) = error.downcast_ref::<io::Error>() {
            if matches!(
                io_error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) {
                return true;
            }
        }
        source = error.source();
    }
    false
}

fn truncate(text: &mut String, limit: usize) {
    if text.len() > limit {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
}

/// A `Retry-After` header as a wait, or `None`.
///
/// The header is a count of seconds or an HTTP date. A value that is
/// neither, or a date already past, states no wait.
fn retry_after(header: &str, now: SystemTime) -> Option<Duration> {
    let header = header.trim();
    if !header.is_empty() && header.bytes().all(|byte| byte.is_ascii_digit()) {
        return header.parse().ok().map(Duration::from_secs);
    }
    http_date(header)?.duration_since(now).ok()
}

/// An HTTP date in its preferred form, `Sun, 06 Nov 1994 08:49:37 GMT`.
fn http_date(text: &str) -> Option<SystemTime> {
    let parts: Vec<&str> = text.split_ascii_whitespace().collect();
    let [_weekday, day, month, year, time, "GMT"] = parts.as_slice() else {
        return None;
    };
    let day: u32 = day.parse().ok()?;
    let month = 1 + u32::try_from(
        [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ]
        .iter()
        .position(|name| name == month)?,
    )
    .ok()?;
    let year: i64 = year.parse().ok()?;
    let clock: Vec<u64> = time
        .split(':')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let [hours, minutes, seconds] = clock.as_slice() else {
        return None;
    };
    if !(1..=31).contains(&day) || *hours > 23 || *minutes > 59 || *seconds > 60 {
        return None;
    }
    let days = u64::try_from(days_from_civil(year, month, day)).ok()?;
    let since_epoch = days * 86_400 + hours * 3_600 + minutes * 60 + seconds;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(since_epoch))
}

/// Days from 1970-01-01 to the given proleptic Gregorian date.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = i64::from((month + 9) % 12);
    let day_of_year = (153 * month_from_march + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transient(retry_after: Option<Duration>) -> Failed {
        Failed::Undelivered {
            undelivered: Undelivered::delivery(DeliveryCause::ServerError, "503"),
            retryable: true,
            retry_after,
        }
    }

    #[test]
    fn without_a_policy_there_is_one_attempt() {
        let mut calls = 0;
        let (outcome, made) = with_retry::<()>(None, || {
            calls += 1;
            Err(transient(None))
        });
        assert!(outcome.is_err());
        assert_eq!((made, calls), (1, 1));
    }

    #[test]
    fn a_transient_failure_is_retried_up_to_the_declared_attempts() {
        let policy = RetryPolicy {
            attempts: 3,
            delay: Duration::ZERO,
        };
        let mut calls = 0;
        let (outcome, made) = with_retry::<()>(Some(policy), || {
            calls += 1;
            Err(transient(None))
        });
        assert!(outcome.is_err());
        assert_eq!((made, calls), (3, 3));
    }

    #[test]
    fn a_later_success_states_the_attempt_it_came_at() {
        let policy = RetryPolicy {
            attempts: 3,
            delay: Duration::ZERO,
        };
        let mut calls = 0;
        let (outcome, made) = with_retry(Some(policy), || {
            calls += 1;
            if calls < 2 {
                Err(transient(None))
            } else {
                Ok("answer")
            }
        });
        assert_eq!(outcome, Ok("answer"));
        assert_eq!(made, 2);
    }

    #[test]
    fn a_rejection_and_an_unusable_answer_are_never_retried() {
        let policy = RetryPolicy {
            attempts: 5,
            delay: Duration::ZERO,
        };
        let (_, made) = with_retry::<()>(Some(policy), || {
            Err(Failed::Rejected {
                status: 400,
                detail: String::new(),
            })
        });
        assert_eq!(made, 1);
        let (_, made) = with_retry::<()>(Some(policy), || {
            Err(Failed::delivery(
                DeliveryCause::UnusableResponse,
                "x".into(),
                false,
            ))
        });
        assert_eq!(made, 1);
    }

    #[test]
    fn a_longer_retry_after_is_waited() {
        let policy = RetryPolicy {
            attempts: 2,
            delay: Duration::ZERO,
        };
        let started = std::time::Instant::now();
        let _ = with_retry::<()>(Some(policy), || {
            Err(transient(Some(Duration::from_millis(30))))
        });
        assert!(started.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn retry_after_reads_seconds_and_dates() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(784_111_770);
        assert_eq!(retry_after("7", now), Some(Duration::from_secs(7)));
        assert_eq!(
            retry_after("Sun, 06 Nov 1994 08:49:37 GMT", now),
            Some(Duration::from_secs(7))
        );
        assert_eq!(retry_after("Sun, 06 Nov 1994 08:49:00 GMT", now), None);
        assert_eq!(retry_after("soon", now), None);
        assert_eq!(retry_after("", now), None);
    }

    #[test]
    fn an_http_date_is_read_against_the_epoch() {
        assert_eq!(
            http_date("Thu, 01 Jan 1970 00:00:01 GMT"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1))
        );
        assert_eq!(
            http_date("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(784_111_777))
        );
        assert_eq!(http_date("Sun, 06 Nov 1994 08:49:37 UTC"), None);
        assert_eq!(http_date("Sun, 32 Nov 1994 08:49:37 GMT"), None);
        assert_eq!(http_date("Sun, 06 Nov 1994 25:49:37 GMT"), None);
    }

    #[test]
    fn a_long_detail_is_cut_at_a_character_boundary() {
        let mut text = "é".repeat(5);
        truncate(&mut text, 5);
        assert_eq!(text, "éé");
    }
}
