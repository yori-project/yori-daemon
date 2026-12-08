//! Several attempts at once, the first to succeed taken:
//! a relay's name may have an IPv4 and an IPv6 address, and the path to
//! either may drop everything, so each is tried at the same time.

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use std::net::IpAddr;
use std::time::Duration;

/// Run `attempts` at once until one succeeds or `patience` is up: the one
/// that did, or what each that finished came to. One still under way when
/// time is up adds nothing: what another said is never lost for it.
pub(super) async fn first<T, E, F>(attempts: impl IntoIterator<Item = F>, patience: Duration) -> Result<T, Vec<E>>
where
    F: Future<Output = Result<T, E>>,
{
    let mut trying: FuturesUnordered<F> = attempts.into_iter().collect();
    let mut failed = Vec::new();
    let up = tokio::time::sleep(patience);
    tokio::pin!(up);
    loop {
        tokio::select! {
            next = trying.next() => match next {
                Some(Ok(done)) => return Ok(done),
                Some(Err(e)) => failed.push(e),
                None => return Err(failed),
            },
            () = &mut up => return Err(failed),
        }
    }
}

/// The first IPv4 and the first IPv6 address in `addresses`: one of each
/// kind is tried.
pub(super) fn first_of_each(addresses: &[IpAddr]) -> impl Iterator<Item = IpAddr> + '_ {
    [addresses.iter().find(|a| a.is_ipv4()), addresses.iter().find(|a| a.is_ipv6())].into_iter().flatten().copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::future::BoxFuture;

    const PATIENCE: Duration = Duration::from_millis(50);

    fn failing(why: &'static str) -> BoxFuture<'static, Result<u8, &'static str>> {
        Box::pin(async move { Err(why) })
    }

    fn pending() -> BoxFuture<'static, Result<u8, &'static str>> {
        Box::pin(std::future::pending())
    }

    #[tokio::test]
    async fn one_refused_and_one_never_answering_gives_the_refusal() {
        assert_eq!(first([failing("refused"), pending()], PATIENCE).await, Err(vec!["refused"]));
        assert_eq!(first([pending(), failing("refused")], PATIENCE).await, Err(vec!["refused"]));
    }

    #[tokio::test]
    async fn the_first_to_succeed_is_taken_whatever_failed_before() {
        let succeeding: BoxFuture<'static, Result<u8, &'static str>> = Box::pin(async { Ok(7) });
        assert_eq!(first([failing("refused"), succeeding, pending()], PATIENCE).await, Ok(7));
    }

    #[tokio::test]
    async fn every_failure_is_kept_and_none_under_way_is_waited_past_its_time() {
        assert_eq!(first([failing("one"), failing("two")], PATIENCE).await, Err(vec!["one", "two"]));
        let started = tokio::time::Instant::now();
        assert_eq!(first([pending()], PATIENCE).await, Err(vec![]));
        assert!(started.elapsed() < 20 * PATIENCE);
    }

    #[test]
    fn one_address_of_each_kind_is_tried() {
        let addresses: Vec<IpAddr> =
            ["::1", "127.0.0.1", "::2", "127.0.0.2"].iter().map(|a| a.parse().unwrap()).collect();
        let tried: Vec<IpAddr> = first_of_each(&addresses).collect();
        assert_eq!(tried, [addresses[1], addresses[0]]);
    }
}
