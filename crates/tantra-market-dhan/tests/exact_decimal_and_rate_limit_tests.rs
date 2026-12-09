use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use futures::{SinkExt, StreamExt};
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Tick};
use tantra_market_core::{
    BackpressurePolicy, FixedFeedClock, MarketDataFeed, MdError, Mode, QuoteRateLimiter,
    StaticTokenProvider, Subscription, SymbolMapper, TokenProvider, WsConfig,
};
use tantra_market_dhan::protocol::{FeedPacket, ResponseHeader, TickerData};
use tantra_market_dhan::{DhanFeed, try_packet_to_tick};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::protocol::Message;

async fn spawn_http_sequence(responses: Vec<&'static str>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let resps = Arc::new(responses);
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let idx = hits_srv.fetch_add(1, Ordering::SeqCst);
            let body = resps
                .get(idx)
                .copied()
                .unwrap_or_else(|| *resps.last().expect("at least one response"));
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let _ = sock.write_all(body.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    (format!("http://{addr}/v2/marketfeed/ltp"), hits)
}

fn dhan_ticker_packet(security_id: u32, ltp: f32, ltt: i32) -> Vec<u8> {
    let mut bytes = vec![2u8];
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.push(1u8); // NSE_EQ
    bytes.extend_from_slice(&security_id.to_le_bytes());
    bytes.extend_from_slice(&ltp.to_le_bytes());
    bytes.extend_from_slice(&ltt.to_le_bytes());
    bytes
}

fn reliance() -> InstrumentId {
    InstrumentId::try_new(Exchange::Nse, "RELIANCE")
        .unwrap()
        .with_token("2885")
}

#[tokio::test]
async fn dhan_snapshot_parses_exact_decimal_and_broker_or_epoch_timestamps() {
    let body_with_ts =
        r#"{"data":{"NSE_EQ":{"2885":{"last_price":2450.10,"last_trade_time":1700000123}}}}"#;
    let resp1 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_with_ts.len(),
        body_with_ts
    );
    let (rest_url, _) = spawn_http_sequence(vec![Box::leak(resp1.into_boxed_str())]).await;

    let pinned = Utc.with_ymd_and_hms(2026, 5, 1, 9, 15, 0).unwrap();
    let clock = Arc::new(FixedFeedClock::new(pinned));
    let token: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new("TOK"));
    let feed = DhanFeed::with_config(
        "C1",
        "ws://127.0.0.1:1",
        rest_url,
        token,
        WsConfig::default(),
    )
    .with_clock(clock);

    let ticks = feed.fetch_snapshot(&[reliance()]).await.unwrap();
    assert_eq!(ticks.len(), 1);
    match &ticks[0] {
        Tick::Ltp {
            price,
            exchange_ts,
            receive_ts,
            ..
        } => {
            assert_eq!(price.value(), Decimal::from_str_exact("2450.10").unwrap());
            assert_eq!(price.value().scale(), 2);
            assert_eq!(
                *exchange_ts,
                DateTime::from_timestamp(1_700_000_123, 0).unwrap()
            );
            assert_eq!(*receive_ts, pinned);
        }
        other => panic!("expected Ltp tick, got {other:?}"),
    }

    // Without timestamp or HTTP Date header -> DateTime::UNIX_EPOCH (never forged Utc::now()).
    let body_no_ts = r#"{"data":{"NSE_EQ":{"2885":{"last_price":2450.10}}}}"#;
    let resp2 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_no_ts.len(),
        body_no_ts
    );
    let (rest_url2, _) = spawn_http_sequence(vec![Box::leak(resp2.into_boxed_str())]).await;
    let feed2 = feed.with_rest_url(rest_url2);
    let ticks2 = feed2.fetch_snapshot(&[reliance()]).await.unwrap();
    match &ticks2[0] {
        Tick::Ltp { exchange_ts, .. } => assert_eq!(*exchange_ts, DateTime::UNIX_EPOCH),
        other => panic!("expected Ltp tick, got {other:?}"),
    }
}

#[tokio::test]
async fn dhan_snapshot_and_binary_reject_invalid_prices_with_decode_error() {
    for bad_body in [
        r#"{"data":{"NSE_EQ":{"2885":{"last_price":-10.5}}}}"#,
        r#"{"data":{"NSE_EQ":{"2885":{"last_price":null}}}}"#,
        r#"{"data":{"NSE_EQ":{"2885":{"last_price":"nan"}}}}"#,
    ] {
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            bad_body.len(),
            bad_body
        );
        let (rest_url, _) = spawn_http_sequence(vec![Box::leak(resp.into_boxed_str())]).await;
        let token: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new("TOK"));
        let feed = DhanFeed::with_config(
            "C1",
            "ws://127.0.0.1:1",
            rest_url,
            token,
            WsConfig::default(),
        );
        let err = feed.fetch_snapshot(&[reliance()]).await.unwrap_err();
        assert!(matches!(err, MdError::Decode(_)), "{err:?}");
    }

    let mapper = RwLock::new(SymbolMapper::new());
    mapper.write().await.register("1|2885", reliance());
    let now = Utc.with_ymd_and_hms(2026, 5, 1, 9, 15, 0).unwrap();

    for bad_price in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.25] {
        let packet = FeedPacket::Ticker(
            ResponseHeader {
                response_code: 2,
                message_length: 16,
                exchange_segment: 1,
                security_id: 2885,
            },
            TickerData {
                last_price: bad_price,
                last_trade_time: 1_700_000_000,
            },
        );
        let err = try_packet_to_tick(&packet, &mapper, now).await.unwrap_err();
        assert!(matches!(err, MdError::Decode(_)), "{err:?}");
    }

    // Valid golden f32 -> exact Decimal rounded to exchange precision.
    let valid = FeedPacket::Ticker(
        ResponseHeader {
            response_code: 2,
            message_length: 16,
            exchange_segment: 1,
            security_id: 2885,
        },
        TickerData {
            last_price: f64::from(2450.10_f32),
            last_trade_time: 1_700_000_000,
        },
    );
    let tick = try_packet_to_tick(&valid, &mapper, now)
        .await
        .unwrap()
        .expect("tick");
    match tick {
        Tick::Ltp { price, .. } => {
            assert_eq!(price.value(), Decimal::from_str_exact("2450.10").unwrap());
        }
        other => panic!("expected Ltp, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn dhan_rate_limiter_paces_burst_exhaustion_under_virtual_time() {
    let limiter = QuoteRateLimiter::for_dhan();
    let start = tokio::time::Instant::now();
    limiter.acquire().await;
    assert_eq!(start.elapsed(), Duration::ZERO);
    limiter.acquire().await;
    assert!(start.elapsed() >= Duration::from_secs(1));
}

#[tokio::test]
async fn dhan_reconnect_gap_fill_retries_once_on_429_and_tracks_clock_and_coalescing() {
    let ws_listener = TcpListener::bind("127.0.0.1:0").await.expect("ws bind");
    let ws_addr = ws_listener.local_addr().unwrap();

    let ok_body = r#"{"data":{"NSE_EQ":{"2885":{"last_price":2950.25}}}}"#;
    let resp_429 = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let resp_200 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        ok_body.len(),
        ok_body
    );
    let (rest_url, rest_hits) =
        spawn_http_sequence(vec![resp_429, Box::leak(resp_200.into_boxed_str())]).await;

    let ws_task = tokio::spawn(async move {
        let (s1, _) = ws_listener.accept().await.unwrap();
        let mut ws1 = accept_async(s1).await.unwrap();
        let _ = ws1.next().await; // initial subscribe
        // Send 3 fast ticks before closing so slow channel (cap = 1) coalesces.
        for (px, ts) in [
            (2940.0_f32, 1_700_000_001),
            (2941.0_f32, 1_700_000_002),
            (2942.0_f32, 1_700_000_003),
        ] {
            let _ = ws1
                .send(Message::Binary(dhan_ticker_packet(2885, px, ts)))
                .await;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
        let _ = ws1.close(None).await;

        let (s2, _) = ws_listener.accept().await.unwrap();
        let mut ws2 = accept_async(s2).await.unwrap();
        let _ = ws2.next().await; // replayed subscribe
        let _ = ws2
            .send(Message::Binary(dhan_ticker_packet(
                2885,
                2960.50,
                1_700_000_010,
            )))
            .await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    });

    let t0 = Utc.with_ymd_and_hms(2026, 5, 1, 9, 15, 0).unwrap();
    let clock = Arc::new(FixedFeedClock::new(t0));
    let provider: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new("TOK_DHAN"));
    let feed = DhanFeed::with_config(
        "C123",
        format!("ws://{ws_addr}"),
        rest_url,
        provider,
        WsConfig {
            initial_reconnect_delay_secs: 1,
            max_reconnect_delay_secs: 1,
            max_reconnect_attempts: Some(3),
            ..Default::default()
        },
    )
    .with_clock(clock.clone())
    .with_rate_limiter(Arc::new(QuoteRateLimiter::custom(100, 10)))
    .with_backpressure(1, 16, BackpressurePolicy::CoalesceLatest);

    feed.connect().await.unwrap();
    let mut stream = feed
        .subscribe(vec![Subscription::new(reliance(), Mode::Ltp)])
        .await
        .unwrap();

    // Let all 3 pre-close ticks hit channel (cap=1 -> coalesces 2941/2942).
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Advance clock before reading to confirm last_tick_age uses injected FeedClock.
    clock.advance(Duration::from_secs(7));
    let health = feed.feed_health();
    assert!(health.last_tick_age.is_some());
    assert!(health.last_tick_age.unwrap() >= Duration::from_secs(7));

    let mut seen_prices = Vec::new();
    while seen_prices.len() < 6 {
        let tick = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("timed out")
            .expect("stream ended");
        if let Tick::Ltp { price, .. } = tick {
            seen_prices.push(price.value());
        }
        if seen_prices.contains(&Decimal::from_str_exact("2960.50").unwrap())
            && seen_prices.contains(&Decimal::from_str_exact("2950.25").unwrap())
        {
            break;
        }
    }

    assert_eq!(rest_hits.load(Ordering::SeqCst), 2, "429 + single retry");
    assert!(
        seen_prices.contains(&Decimal::from_str_exact("2950.25").unwrap()),
        "missing snapshot gap-fill price in {seen_prices:?}"
    );
    assert!(
        seen_prices.contains(&Decimal::from_str_exact("2960.50").unwrap()),
        "missing post-reconnect tick in {seen_prices:?}"
    );
    assert!(
        feed.feed_health().dropped_count >= 1,
        "slow consumer coalescing must increment dropped_count"
    );

    feed.disconnect().await;
    ws_task.abort();
}

#[tokio::test]
async fn dhan_rejects_subscriptions_above_shard_capacity() {
    let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let ws_task = tokio::spawn(async move {
        let (sock, _) = ws_listener.accept().await.unwrap();
        let _ws = accept_async(sock).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let feed = DhanFeed::with_url("C1", "TOK", format!("ws://{ws_addr}"));
    feed.connect().await.unwrap();

    // 25_001 instruments exceeds FeedShardConfig::for_dhan() (5_000 * 5 = 25_000).
    let subs: Vec<Subscription> = (1..=25_001)
        .map(|i| {
            let inst = InstrumentId::try_new(Exchange::Nse, format!("SYM{i}"))
                .unwrap()
                .with_token(i.to_string());
            Subscription::new(inst, Mode::Ltp)
        })
        .collect();
    let err = feed.subscribe(subs).await.err().expect("exceeds capacity");
    assert!(matches!(err, MdError::SubscriptionFailed(_)), "{err:?}");

    feed.disconnect().await;
    ws_task.abort();
}
