//! Paused-time tests for [`QuoteRateLimiter`] (`gap 0021`).

use std::time::Duration;

use tantra_market_core::QuoteRateLimiter;
use tokio::time::Instant;

#[tokio::test(start_paused = true)]
async fn zerodha_rate_limiter_enforces_one_permit_per_second() {
    let limiter = QuoteRateLimiter::for_zerodha();
    let t0 = Instant::now();

    // First permit consumes the initial burst immediately.
    limiter.acquire().await;
    assert_eq!(t0.elapsed(), Duration::ZERO);

    // Second permit must wait 1 full second.
    limiter.acquire().await;
    assert_eq!(t0.elapsed(), Duration::from_secs(1));

    // Third permit waits another full second.
    limiter.acquire().await;
    assert_eq!(t0.elapsed(), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn custom_burst_permits_then_throttles() {
    let limiter = QuoteRateLimiter::custom(4, 2); // 250ms interval, burst 2
    let t0 = Instant::now();

    limiter.acquire().await;
    limiter.acquire().await;
    assert_eq!(t0.elapsed(), Duration::ZERO);

    limiter.acquire().await;
    assert_eq!(t0.elapsed(), Duration::from_millis(250));
}
