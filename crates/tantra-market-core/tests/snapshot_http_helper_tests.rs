use std::time::Duration;

use reqwest::StatusCode;
use tantra_market_core::{
    DEFAULT_SNAPSHOT_TIMEOUT, MdError, StaticTokenProvider, TokenProvider, snapshot_status_error,
};

#[test]
fn status_mapping_table() {
    let ctx = "ctx";
    assert!(matches!(
        snapshot_status_error(StatusCode::UNAUTHORIZED, None, ctx),
        MdError::Auth(_)
    ));
    assert!(matches!(
        snapshot_status_error(StatusCode::FORBIDDEN, None, ctx),
        MdError::Auth(_)
    ));
    assert!(matches!(
        snapshot_status_error(StatusCode::TOO_MANY_REQUESTS, Some("3"), ctx),
        MdError::RateLimited { retry_after: Some(d) } if d == Duration::from_secs(3)
    ));
    assert!(matches!(
        snapshot_status_error(StatusCode::TOO_MANY_REQUESTS, Some("soon"), ctx),
        MdError::RateLimited { retry_after: None }
    ));
    for s in [
        StatusCode::REQUEST_TIMEOUT,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::BAD_REQUEST,
        StatusCode::NOT_FOUND,
    ] {
        assert!(matches!(
            snapshot_status_error(s, None, ctx),
            MdError::Transport(_)
        ));
    }
    assert_eq!(DEFAULT_SNAPSHOT_TIMEOUT, Duration::from_secs(10));
}

#[tokio::test]
async fn static_provider_redacts_token() {
    let p = StaticTokenProvider::new("SUPER_SECRET_TOKEN");
    assert!(!format!("{p:?}").contains("SUPER_SECRET_TOKEN"));
    let t = p.access_token().await.map_err(|e| e.to_string());
    let t = match t {
        Ok(t) => t,
        Err(e) => panic!("token: {e}"),
    };
    assert!(!format!("{t:?}").contains("SUPER_SECRET_TOKEN"));
    assert_eq!(t.expose_secret(), "SUPER_SECRET_TOKEN");
    p.set_token("NEXT").await;
    let t2 = p.access_token().await.map_err(|e| e.to_string());
    assert!(matches!(t2, Ok(ref t) if t.expose_secret() == "NEXT"));
}
