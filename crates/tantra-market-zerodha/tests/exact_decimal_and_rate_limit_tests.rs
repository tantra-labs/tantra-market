use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use futures::{SinkExt, StreamExt};
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Tick};
use tantra_market_core::{
    BackpressurePolicy, FixedFeedClock, MarketDataFeed, MdError, Mode, QuoteRateLimiter,
    StaticTokenProvider, Subscription, SymbolMapper, TokenProvider, WsConfig,
};
use tantra_market_zerodha::protocol::{Packet, decode_message};
use tantra_market_zerodha::{KiteFeed, try_packet_to_tick};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Notify, RwLock};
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
    (format!("http://{addr}"), hits)
}

fn kite_ltp_frame(token: u32, paise: i32) -> Vec<u8> {
    let mut bytes = vec![1u8, 0u8];
    bytes.extend_from_slice(&8i16.to_le_bytes());
    bytes.extend_from_slice(&token.to_le_bytes());
    bytes.extend_from_slice(&paise.to_le_bytes());
    bytes
}

fn infy() -> InstrumentId {
    InstrumentId::try_new(Exchange::Nse, "INFY")
        .unwrap()
        .with_token("408065")
}

#[tokio::test]
async fn kite_snapshot_parses_exact_decimal_and_broker_or_epoch_timestamps() {
    let body_with_ts = r#"{"data":{"NSE:INFY":{"instrument_token":408065,"last_price":2450.10,"timestamp":"2026-05-01T09:15:30Z"}}}"#;
    let resp1 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_with_ts.len(),
        body_with_ts
    );
    let (rest_url, _) = spawn_http_sequence(vec![Box::leak(resp1.into_boxed_str())]).await;

    let pinned = Utc.with_ymd_and_hms(2026, 5, 1, 9, 16, 0).unwrap();
    let clock = Arc::new(FixedFeedClock::new(pinned));
    let token: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new("KTOK"));
    let feed = KiteFeed::with_config(
        "KAPI",
        "ws://127.0.0.1:1",
        rest_url,
        token,
        WsConfig::default(),
    )
    .with_clock(clock);

    let ticks = feed.fetch_snapshot(&[infy()]).await.unwrap();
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
                Utc.with_ymd_and_hms(2026, 5, 1, 9, 15, 30).unwrap()
            );
            assert_eq!(*receive_ts, pinned);
        }
        other => panic!("expected Ltp, got {other:?}"),
    }

    // Without timestamp or HTTP Date header -> DateTime::UNIX_EPOCH.
    let body_no_ts = r#"{"data":{"NSE:INFY":{"instrument_token":408065,"last_price":2450.10}}}"#;
    let resp2 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body_no_ts.len(),
        body_no_ts
    );
    let (rest_url2, _) = spawn_http_sequence(vec![Box::leak(resp2.into_boxed_str())]).await;
    let feed2 = feed.with_rest_url(rest_url2);
    let ticks2 = feed2.fetch_snapshot(&[infy()]).await.unwrap();
    match &ticks2[0] {
        Tick::Ltp { exchange_ts, .. } => assert_eq!(*exchange_ts, DateTime::UNIX_EPOCH),
        other => panic!("expected Ltp, got {other:?}"),
    }
}

#[tokio::test]
async fn kite_snapshot_and_binary_reject_invalid_prices_with_decode_error() {
    for bad_body in [
        r#"{"data":{"NSE:INFY":{"instrument_token":408065,"last_price":-5.25}}}"#,
        r#"{"data":{"NSE:INFY":{"instrument_token":408065,"last_price":null}}}"#,
        r#"{"data":{"NSE:INFY":{"instrument_token":408065,"last_price":"100.0"}}}"#,
    ] {
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            bad_body.len(),
            bad_body
        );
        let (rest_url, _) = spawn_http_sequence(vec![Box::leak(resp.into_boxed_str())]).await;
        let token: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new("KTOK"));
        let feed = KiteFeed::with_config(
            "KAPI",
            "ws://127.0.0.1:1",
            rest_url,
            token,
            WsConfig::default(),
        );
        let err = feed.fetch_snapshot(&[infy()]).await.unwrap_err();
        assert!(matches!(err, MdError::Decode(_)), "{err:?}");
    }

    // Mode::Ltp negative paise rejects with MdError::Decode, and positive Mode::Ltp uses UNIX_EPOCH.
    let modes = RwLock::new(std::collections::HashMap::new());
    modes.write().await.insert(408_065, Mode::Ltp);
    let mapper = RwLock::new(SymbolMapper::new());
    mapper.write().await.register("408065", infy());
    let pinned = Utc.with_ymd_and_hms(2026, 5, 1, 9, 15, 0).unwrap();

    let bad_frame = kite_ltp_frame(408_065, -250);
    let bad_pkt: Packet = decode_message(&bad_frame).unwrap().remove(0);
    let err = try_packet_to_tick(&bad_pkt, &modes, &mapper, pinned)
        .await
        .unwrap_err();
    assert!(matches!(err, MdError::Decode(_)), "{err:?}");

    let good_frame = kite_ltp_frame(408_065, 245_010);
    let good_pkt = decode_message(&good_frame).unwrap().remove(0);
    let tick = try_packet_to_tick(&good_pkt, &modes, &mapper, pinned)
        .await
        .unwrap()
        .expect("tick");
    match tick {
        Tick::Ltp {
            price,
            exchange_ts,
            receive_ts,
            ..
        } => {
            assert_eq!(price.value(), Decimal::from_str_exact("2450.10").unwrap());
            assert_eq!(exchange_ts, DateTime::UNIX_EPOCH);
            assert_eq!(receive_ts, pinned);
        }
        other => panic!("expected Ltp, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn kite_rate_limiter_paces_burst_exhaustion_under_virtual_time() {
    let limiter = QuoteRateLimiter::for_zerodha();
    let start = tokio::time::Instant::now();
    limiter.acquire().await;
    assert_eq!(start.elapsed(), Duration::ZERO);
    limiter.acquire().await;
    assert!(start.elapsed() >= Duration::from_secs(1));
}

#[tokio::test]
async fn kite_reconnect_gap_fill_retries_once_on_429_and_tracks_clock_and_coalescing() {
    let ws_listener = TcpListener::bind("127.0.0.1:0").await.expect("ws bind");
    let ws_addr = ws_listener.local_addr().unwrap();

    let ok_body = r#"{"data":{"NSE:INFY":{"instrument_token":408065,"last_price":1525.75}}}"#;
    let resp_429 = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let resp_200 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        ok_body.len(),
        ok_body
    );
    let (rest_url, rest_hits) =
        spawn_http_sequence(vec![resp_429, Box::leak(resp_200.into_boxed_str())]).await;

    let batch_sent = Arc::new(Notify::new());
    let batch_sent_srv = batch_sent.clone();
    let ws_task = tokio::spawn(async move {
        let (s1, _) = ws_listener.accept().await.unwrap();
        let _ = s1.set_nodelay(true);
        let mut ws1 = accept_async(s1).await.unwrap();
        for _ in 0..2 {
            let _ = ws1.next().await; // subscribe + mode
        }
        for paise in [151_000, 151_100, 151_200] {
            let _ = ws1
                .send(Message::Binary(kite_ltp_frame(408_065, paise)))
                .await;
        }
        batch_sent_srv.notify_one();
        tokio::time::sleep(Duration::from_millis(60)).await;
        let _ = ws1.close(None).await;

        let (s2, _) = ws_listener.accept().await.unwrap();
        let _ = s2.set_nodelay(true);
        let mut ws2 = accept_async(s2).await.unwrap();
        for _ in 0..2 {
            let _ = ws2.next().await; // replayed subscribe + mode
        }
        let _ = ws2
            .send(Message::Binary(kite_ltp_frame(408_065, 153_250)))
            .await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    });

    let t0 = Utc.with_ymd_and_hms(2026, 5, 1, 9, 15, 0).unwrap();
    let clock = Arc::new(FixedFeedClock::new(t0));
    let provider: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new("KTOK"));
    let feed = KiteFeed::with_config(
        "KAPI",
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
        .subscribe(vec![Subscription::new(infy(), Mode::Ltp)])
        .await
        .unwrap();

    // Wait for all 3 pre-close ticks to be flushed before draining the slow stream (cap=1).
    batch_sent.notified().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    clock.advance(Duration::from_secs(9));
    let health = feed.feed_health();
    assert!(health.last_tick_age.is_some());
    assert!(health.last_tick_age.unwrap() >= Duration::from_secs(9));

    let mut seen_prices = Vec::new();
    while seen_prices.len() < 6 {
        let tick = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("timed out")
            .expect("stream ended");
        if let Tick::Ltp { price, .. } = tick {
            seen_prices.push(price.value());
        }
        if seen_prices.contains(&Decimal::from_str_exact("1525.75").unwrap())
            && seen_prices.contains(&Decimal::from_str_exact("1532.50").unwrap())
        {
            break;
        }
    }

    assert_eq!(rest_hits.load(Ordering::SeqCst), 2, "429 + single retry");
    assert!(
        seen_prices.contains(&Decimal::from_str_exact("1525.75").unwrap()),
        "missing snapshot gap-fill price in {seen_prices:?}"
    );
    assert!(
        seen_prices.contains(&Decimal::from_str_exact("1532.50").unwrap()),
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
async fn kite_chunks_subscriptions_at_3000_tokens_and_rejects_over_9000() {
    let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let sent_srv = sent.clone();

    let ws_task = tokio::spawn(async move {
        let (sock, _) = ws_listener.accept().await.unwrap();
        let _ = sock.set_nodelay(true);
        let mut ws = accept_async(sock).await.unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(txt) = msg {
                sent_srv.lock().unwrap().push(txt);
            }
        }
    });

    let feed = KiteFeed::with_url("KAPI", "KTOK", format!("ws://{ws_addr}"));
    feed.connect().await.unwrap();

    // 3_500 unique instruments -> must chunk subscribe (2 msgs) and mode (2 msgs) at 3,000.
    let subs_3500: Vec<Subscription> = (1..=3_500)
        .map(|i| {
            let inst = InstrumentId::try_new(Exchange::Nse, format!("SYM{i}"))
                .unwrap()
                .with_token(i.to_string());
            Subscription::new(inst, Mode::Ltp)
        })
        .collect();
    let _stream = feed.subscribe(subs_3500).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let msgs = sent.lock().unwrap().clone();
    assert_eq!(
        msgs.len(),
        4,
        "expected 2 subscribe chunks + 2 mode chunks for 3,500 tokens, got {msgs:?}"
    );
    assert!(msgs[0].contains("\"subscribe\""));
    assert!(msgs[1].contains("\"subscribe\""));
    assert!(msgs[2].contains("\"mode\""));
    assert!(msgs[3].contains("\"mode\""));

    // > 9_000 unique instruments -> rejected with MdError::SubscriptionFailed.
    let subs_9001: Vec<Subscription> = (1..=9_001)
        .map(|i| {
            let inst = InstrumentId::try_new(Exchange::Nse, format!("SYM{i}"))
                .unwrap()
                .with_token(i.to_string());
            Subscription::new(inst, Mode::Ltp)
        })
        .collect();
    let err = feed
        .subscribe(subs_9001)
        .await
        .err()
        .expect("over 9,000 cap");
    assert!(matches!(err, MdError::SubscriptionFailed(_)), "{err:?}");

    feed.disconnect().await;
    ws_task.abort();
}
