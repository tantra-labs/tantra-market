use std::sync::Arc;
use std::time::Duration;

use tantra_core::{Exchange, InstrumentId};
use tantra_market_core::{MarketDataFeed, MdError, StaticTokenProvider, TokenProvider, WsConfig};
use tantra_market_zerodha::KiteFeed;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TOKEN: &str = "SECRET_ACCESS_TOKEN_XYZ";

async fn serve(response: Option<&'static str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                match response {
                    Some(r) => {
                        let _ = sock.write_all(r.as_bytes()).await;
                        let _ = sock.shutdown().await;
                    }
                    None => tokio::time::sleep(Duration::from_secs(30)).await,
                }
            });
        }
    });
    format!("http://{addr}")
}

fn feed(rest: String) -> KiteFeed {
    let provider: Arc<dyn TokenProvider> = Arc::new(StaticTokenProvider::new(TOKEN));
    KiteFeed::with_config(
        "api_key",
        "ws://127.0.0.1:1",
        rest,
        provider,
        WsConfig::default(),
    )
}

fn inst() -> Vec<InstrumentId> {
    vec![
        InstrumentId::try_new(Exchange::Nse, "INFY")
            .expect("instrument")
            .with_token("408065"),
    ]
}

async fn err_for(response: Option<&'static str>) -> MdError {
    let f = feed(serve(response).await).with_snapshot_timeout(Duration::from_millis(200));
    let started = std::time::Instant::now();
    let err = f.fetch_snapshot(&inst()).await.expect_err("must fail");
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!err.to_string().contains(TOKEN));
    err
}

#[tokio::test]
async fn unauthorized_maps_to_auth() {
    let e = err_for(Some(
        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ))
    .await;
    assert!(matches!(e, MdError::Auth(_)), "{e:?}");
}

#[tokio::test]
async fn too_many_requests_maps_to_rate_limited() {
    let e = err_for(Some(
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 3\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ))
    .await;
    assert!(
        matches!(e, MdError::RateLimited { retry_after: Some(d) } if d == Duration::from_secs(3)),
        "{e:?}"
    );
}

#[tokio::test]
async fn service_unavailable_maps_to_transport() {
    let e = err_for(Some(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ))
    .await;
    assert!(matches!(e, MdError::Transport(_)), "{e:?}");
}

#[tokio::test]
async fn unresponsive_server_times_out() {
    let e = err_for(None).await;
    assert!(matches!(e, MdError::Timeout), "{e:?}");
}
