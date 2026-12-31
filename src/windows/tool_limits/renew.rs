//! Some saved credentials end after a short time and come with a token that renews them.

use super::super::limit_credentials::{Record, renewals::Renewals};
use super::{Credential, Error, Snapshot, Source, http, third_party::Mode, web};
use std::sync::atomic::{AtomicBool, Ordering};

/// How a source renews its credential.
#[derive(Clone, Copy, PartialEq)]
enum Token {
    /// The same one renews again and again.
    Stays,
    /// It counts once, and the answer brings the next one.
    Once,
}

fn token(source: Source, credential: &Credential) -> Option<Token> {
    match source {
        Source::Web(web::Provider::StepFun)
            if credential.extra_requests && credential.key.contains("...") =>
        {
            Some(Token::Stays)
        }
        Source::ThirdParty(Mode::Sub2Api) if credential.third_party.renews() => Some(Token::Once),
        _ => None,
    }
}

fn refused(token: Token, error: Error) -> bool {
    error == Error::Unauthorized || token == Token::Stays && error == Error::Forbidden
}

fn ask(source: Source, credential: &Credential) -> Result<Credential, Error> {
    let mut next = credential.clone();
    match source {
        Source::ThirdParty(mode) => {
            let request = credential.third_party.request(mode);
            let request = request.ok_or(Error::Invalid)?;
            let renewed = request.renew(&credential.third_party, |host, port, route, body| {
                let method = http::Method::PostJson(body);
                http::request(host, port, route, method, &[], http::RESPONSE_LIMIT)
            });
            (next.key, next.third_party) = renewed?;
        }
        _ => {
            next.key = web::renew_stepfun(&credential.key, |host, route, method, headers| {
                http::request(host, 443, route, method, headers, http::RESPONSE_LIMIT)
            })?;
        }
    }
    Ok(next)
}

/// Reads with a saved credential, and once more with a renewed one if it has ended.
pub(super) fn check(
    source: Source,
    record: &Record,
    credential: &Credential,
    renewals: &Renewals,
    cancelled: &AtomicBool,
    read: impl Fn(&Credential) -> Result<Snapshot, Error>,
) -> Result<Snapshot, Error> {
    if source == Source::Web(web::Provider::Claude) {
        return check_claude(record, credential, renewals, cancelled);
    }
    let Some(token) = token(source, credential) else {
        return read(credential);
    };
    let ask = |credential: &Credential| ask(source, credential);
    check_with(token, record, credential, renewals, cancelled, read, ask)
}

/// claude.ai can give a session a new key with any answer.
fn check_claude(
    record: &Record,
    credential: &Credential,
    renewals: &Renewals,
    cancelled: &AtomicBool,
) -> Result<Snapshot, Error> {
    let (read, key) = web::claude::check(&credential.key, &credential.workspace, cancelled);
    if let Some(key) = key
        && let Ok(turn) = renewals.turn(cancelled)
        && renewals.open(record).is_ok_and(|now| now == *credential)
    {
        let mut next = credential.clone();
        next.key = key.to_string();
        // The old key still works for a while, so the next check can try this again.
        let _ = turn.keep(record, &next);
    }
    read
}

/// Reads with a credential that isn't saved yet. Returns it with its next token if it had ended.
pub(super) fn try_out(
    source: Source,
    mut credential: Credential,
    cancelled: &AtomicBool,
    read: impl Fn(&Credential) -> Result<Snapshot, Error>,
) -> (Credential, Result<Snapshot, Error>) {
    if source == Source::Web(web::Provider::Claude) {
        let (read, key) = web::claude::check(&credential.key, &credential.workspace, cancelled);
        if let Some(key) = key {
            credential.key = key.to_string();
        }
        return (credential, read);
    }
    let first = read(&credential);
    if let (Err(error), Some(token)) = (&first, token(source, &credential))
        && refused(token, *error)
        && let Ok(next) = ask(source, &credential)
    {
        let second = read(&next);
        return (next, second);
    }
    (credential, first)
}

fn check_with(
    token: Token,
    record: &Record,
    credential: &Credential,
    renewals: &Renewals,
    cancelled: &AtomicBool,
    read: impl Fn(&Credential) -> Result<Snapshot, Error>,
    ask: impl FnOnce(&Credential) -> Result<Credential, Error>,
) -> Result<Snapshot, Error> {
    let first = read(credential);
    if !matches!(first, Err(error) if refused(token, error)) {
        return first;
    }
    let unavailable = |_| Error::Unavailable;
    let turn = renewals.turn(cancelled).map_err(unavailable)?;
    // Another copy of the app can have renewed it while this one waited.
    let now = renewals.open(record).map_err(unavailable)?;
    if now != *credential {
        let result = read(&now);
        if !matches!(result, Err(error) if refused(token, error)) {
            return result;
        }
    }
    if token == Token::Once {
        turn.ready().map_err(unavailable)?;
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let next = match ask(&now) {
        Err(error) if refused(token, error) => return first,
        next => next?,
    };
    if token == Token::Once {
        turn.keep(record, &next).map_err(unavailable)?;
        return read(&next);
    }
    let snapshot = read(&next)?;
    // Without it the next check only renews once more.
    let _ = turn.keep(record, &next);
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::super::super::limit_credentials::Credentials;
    use super::*;
    use chrono::Utc;
    use std::cell::RefCell;

    fn key(key: &str) -> Credential {
        Credential::new(key.into(), String::new())
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            rows: Vec::new(),
            observed: Utc::now(),
            spending_enabled: None,
            plan: None,
            notices: Vec::new(),
            accounts: Vec::new(),
            name: None,
        }
    }

    #[test]
    fn an_existing_stepfun_credential_cannot_renew_without_consent() {
        let mut credential: Credential =
            serde_json::from_str(r#"{"key":"synthetic-access...synthetic-refresh"}"#).unwrap();
        let source = Source::Web(web::Provider::StepFun);
        assert!(token(source, &credential).is_none());
        credential.extra_requests = true;
        assert!(token(source, &credential) == Some(Token::Stays));
    }

    /// One check of a saved credential. Only `good` is accepted, and `next` is what a renewal
    /// gives. Returns how it ended and what was sent.
    fn run(
        token: Token,
        folder: &std::path::Path,
        good: &str,
        next: Result<&str, Error>,
    ) -> (Result<(), Error>, Vec<String>) {
        let mut credentials = Credentials::open(folder);
        if credentials.accounts("deepseek").next().is_none() {
            credentials.save(None, "deepseek", &key("old")).unwrap();
        }
        let record = credentials.accounts("deepseek").next().unwrap();
        let renewals = Renewals::new(folder);
        let sent = RefCell::new(Vec::new());
        let result = check_with(
            token,
            record,
            &renewals.open(record).unwrap(),
            &renewals,
            &AtomicBool::new(false),
            |credential| {
                sent.borrow_mut().push(credential.key.clone());
                let good = credential.key == good;
                good.then(snapshot).ok_or(Error::Unauthorized)
            },
            |credential| {
                sent.borrow_mut().push(format!("renew {}", credential.key));
                next.map(key)
            },
        );
        (result.map(|_| ()), sent.into_inner())
    }

    #[test]
    fn an_ended_credential_is_renewed_and_replaced_once_that_worked() {
        for token in [Token::Stays, Token::Once] {
            let root = tempfile::tempdir().unwrap();
            let run = |good, next| run(token, root.path(), good, next);
            assert_eq!(run("old", Ok("new")), (Ok(()), vec!["old".into()]));
            // A failed renewal changes nothing.
            for (error, seen) in [
                (Error::Unauthorized, Error::Unauthorized),
                (Error::Unavailable, Error::Unavailable),
            ] {
                let sent = vec!["old".into(), "renew old".into()];
                assert_eq!(run("new", Err(error)), (Err(seen), sent));
            }
            let sent = ["old", "renew old", "new"].map(String::from).to_vec();
            assert_eq!(run("new", Ok("new")), (Ok(()), sent));
            assert_eq!(
                run("new", Err(Error::Invalid)),
                (Ok(()), vec!["new".into()])
            );
        }
    }

    #[test]
    fn a_token_that_counts_once_is_kept_before_it_is_used() {
        for (token, kept) in [(Token::Stays, "old"), (Token::Once, "new")] {
            let root = tempfile::tempdir().unwrap();
            let result = run(token, root.path(), "other", Ok("new"));
            assert_eq!(result.0, Err(Error::Unauthorized));
            assert_eq!(run(token, root.path(), kept, Ok("")).1, [kept]);
        }
    }

    #[test]
    fn two_copies_of_the_app_renew_once() {
        let root = tempfile::tempdir().unwrap();
        let mut credentials = Credentials::open(root.path());
        credentials.save(None, "deepseek", &key("old")).unwrap();
        let record = credentials.accounts("deepseek").next().unwrap();
        let renewed = std::sync::atomic::AtomicUsize::new(0);
        let both = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    let waited = std::cell::Cell::new(false);
                    let read = |credential: &Credential| {
                        if !waited.replace(true) {
                            both.wait();
                        }
                        let good = credential.key == "new";
                        good.then(snapshot).ok_or(Error::Unauthorized)
                    };
                    let ask = |_: &Credential| {
                        renewed.fetch_add(1, Ordering::Relaxed);
                        Ok(key("new"))
                    };
                    let renewals = Renewals::new(root.path());
                    let never = AtomicBool::new(false);
                    let old = key("old");
                    check_with(Token::Once, record, &old, &renewals, &never, read, ask).unwrap();
                });
            }
        });
        assert_eq!(renewed.load(Ordering::Relaxed), 1);
    }
}
