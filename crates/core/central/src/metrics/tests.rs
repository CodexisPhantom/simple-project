use axum::body::{Body, to_bytes};
use sixm_telemetry::metrics::METRIC_TABLE;
use tower::ServiceExt;

use super::*;
use crate::admin::tests::Own;
use crate::app::build_router;

const ALERTS: &str = include_str!("../../../../../ops/alerts.yml");
const RUNBOOK: &str = include_str!("../../../../../docs/plan/services-runbook.md");

async fn text(state: &AppState) -> String {
    let request = Request::get("/metrics")
        .body(Body::empty())
        .expect("request");
    let response = router(state.clone())
        .oneshot(request)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1 << 20).await.expect("body");
    String::from_utf8(body.to_vec()).expect("a text")
}

#[tokio::test]
async fn requests_and_the_database_are_measured() {
    let Some(it) = Own::new("metrics").await else {
        return;
    };
    it.run(
        "INSERT INTO account.mail_job (to_address, template, payload, created_at, next_attempt_at) \
         SELECT 'ann@example.test', 'verify_email', '{}', to_timestamp(1800000000 - n), \
             CASE WHEN n < 4000 THEN now() END FROM (VALUES (10), (3700), (9000)) AS it (n)",
    )
    .await;
    let send = async |method: &str, path: &str| {
        let request = Request::builder().method(method).uri(path);
        let request = request.body(Body::empty()).expect("request");
        let app = build_router(it.state.clone());
        app.oneshot(request).await.expect("response").status()
    };
    assert_eq!(send("GET", "/v1/servers").await, StatusCode::OK);
    send(
        "POST",
        "/v1/servers/00000000-0000-0000-0000-000000000000/heartbeat",
    )
    .await;
    send("POST", "/v1/reports/diagnostics").await;
    it.state.metrics.ticket_refused("server_full");
    let has = |text: &str, line: &str| {
        assert!(text.lines().any(|it| it == line), "{line} in {text}");
    };
    let shown = text(&it.state).await;
    for line in [
        "sixm_services_browse_us_count 1",
        "sixm_services_heartbeat_us_count 1",
        "sixm_services_heartbeat_errors_total 0",
        "sixm_services_errors_total 0",
        "sixm_services_reports_refused_total 1",
        "sixm_services_tickets_refused_total{reason=\"server_full\"} 1",
        "sixm_services_mail_queued 2",
        "sixm_services_mail_oldest_s 3700",
        "sixm_services_servers_flagged 0",
        "sixm_services_db_up 1",
    ] {
        has(&shown, line);
    }

    // Without a database the metrics are still there, and the last mails too.
    it.state.pool.close().await;
    assert_eq!(
        send("GET", "/v1/servers").await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let shown = text(&it.state).await;
    for line in [
        "sixm_services_db_up 0",
        "sixm_services_errors_total 1",
        "sixm_services_mail_queued 2",
    ] {
        has(&shown, line);
    }
    it.remove().await;
}

#[test]
fn every_alert_has_a_metric_and_a_page_in_the_runbook() {
    let is_word = |it: char| it.is_ascii_alphanumeric() || it == '_';
    let words = ALERTS.split(|it| !is_word(it));
    let mut found = 0;
    for word in words.filter(|it| it.starts_with("sixm_services_")) {
        found += 1;
        let metric = ["_bucket", "_count", "_sum"]
            .iter()
            .find_map(|end| word.strip_suffix(end))
            .unwrap_or(word);
        let is_known = METRIC_TABLE
            .iter()
            .any(|spec| spec.name.split('{').next() == Some(metric));
        assert!(is_known, "no metric is called {word}");
    }
    assert!(found > 0);

    let of = |key: &str| -> Vec<&str> {
        let lines = ALERTS.lines().map(|it| it.trim_start_matches([' ', '-']));
        lines.filter_map(|it| it.strip_prefix(key)).collect()
    };
    let (alerts, pages) = (of("alert: "), of("runbook: "));
    assert_eq!(alerts.len(), pages.len());
    for (alert, page) in alerts.iter().zip(pages) {
        let anchor = page.strip_prefix("docs/plan/services-runbook.md#");
        assert_eq!(anchor, Some(&*alert.to_lowercase()), "{alert}");
        let title = format!("### {alert}");
        assert!(RUNBOOK.lines().any(|it| it == title), "{alert}");
    }
}
