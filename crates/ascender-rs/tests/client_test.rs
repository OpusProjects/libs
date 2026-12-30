mod controller;

use std::sync::Arc;

use ascender_rs::{Ascender, AutomationPort, JobState, JobTemplate, LaunchError, Launched, Runner};
use controller::Controller;
use http_rs::ReqwestSender;
use http_rs::spec::Tls;
use secrets_rs::mock::MockSecrets;
use serde_json::{Map, Value, json};

// The client against a server that answers as a controller does, over real HTTP:
// what is asked, with which credential, and what is made of every answer.

fn client() -> Ascender {
    let secrets = MockSecrets::new()
        .with("cred-token", [("token", "t0ken")])
        .with("cred-login", [("username", "ops"), ("password", "s3cret")])
        .with("cred-empty", [("token", "")]);
    Ascender::new(
        Arc::new(ReqwestSender::new()),
        Arc::new(secrets),
        "my-service/1.2.3",
    )
}

// A controller, and the runner that names it.
async fn controller() -> (Arc<Controller>, Runner) {
    let controller = Controller::start().await;
    let runner = controller.runner("cred-token");
    (controller, runner)
}

#[tokio::test]
async fn a_check_signs_in_with_what_the_credential_has() {
    let (controller, runner) = controller().await;
    let client = client();
    controller.answers("GET me/", 200, json!({"results": [{"username": "ops"}]}));
    client.check("a", &runner).await.unwrap();
    let asked = controller.last();
    assert_eq!(asked.header("authorization"), "Bearer t0ken");
    assert_eq!(asked.header("user-agent"), "my-service/1.2.3");
    assert_eq!(asked.header("accept"), "application/json");

    let login = controller.runner("cred-login");
    client.check("a", &login).await.unwrap();
    // ops:s3cret in Base64
    assert_eq!(
        controller.last().header("authorization"),
        "Basic b3BzOnMzY3JldA=="
    );

    controller.answers("GET me/", 401, json!({"detail": "Invalid token"}));
    let error = client.check("a", &runner).await.unwrap_err();
    assert_eq!(error, r#"HTTP 401: {"detail":"Invalid token"}"#);

    controller.answers("GET me/", 200, "<html>Welcome</html>");
    let error = client.check("a", &runner).await.unwrap_err();
    assert!(error.contains("not JSON"), "{error}");
}

#[tokio::test]
async fn the_templates_come_from_every_page() {
    let (controller, runner) = controller().await;
    let page = "GET job_templates/?order_by=name&page_size=50&page=";
    controller.answers(
        &format!("{page}1"),
        200,
        json!({"next": "/api/v2/job_templates/?page=2", "results": [
            {"id": 42, "name": "clean", "inventory": 7, "ask_limit_on_launch": true,
             "ask_variables_on_launch": true,
             "summary_fields": {"organization": {"name": "Default"}}},
            {"name": "with no id"},
        ]}),
    );
    controller.answers(
        &format!("{page}2"),
        200,
        json!({"next": null, "results": [{"id": 43, "name": "other"}]}),
    );
    let clean = JobTemplate {
        id: 42,
        name: "clean".to_string(),
        organization: Some("Default".to_string()),
        inventory: Some(7),
        accepts_limit: true,
        accepts_variables: true,
    };
    let other = JobTemplate {
        id: 43,
        name: "other".to_string(),
        organization: None,
        inventory: None,
        accepts_limit: false,
        accepts_variables: false,
    };
    let client = client();
    let found = client.templates("a", &runner, None).await.unwrap();
    assert_eq!(found, [clean, other]);

    controller.answers(
        &format!("{page}1&name=a+%26+b"),
        200,
        json!({"next": null, "results": []}),
    );
    let found = client.templates("a", &runner, Some("a & b")).await.unwrap();
    assert_eq!(found, []);

    controller.answers(&format!("{page}1"), 200, json!({}));
    let error = client.templates("a", &runner, None).await.unwrap_err();
    assert_eq!(error, "the list of job templates has no results");
}

#[tokio::test]
async fn a_host_and_a_group_are_found_by_their_exact_name() {
    let (controller, runner) = controller().await;
    let client = client();
    for (name, enabled, found) in [
        ("web01", json!(true), true),
        ("web01", Value::Null, true),
        ("web01", json!(false), false),
        ("WEB01", json!(true), false),
    ] {
        controller.answers(
            "GET inventories/7/hosts/?name=web01",
            200,
            json!({"results": [{"name": name, "enabled": enabled}]}),
        );
        let has = client.has_host("a", &runner, 7, "web01").await.unwrap();
        assert_eq!(has, found, "{name} {enabled}");
    }
    let groups = "GET inventories/7/groups/?name=web";
    controller.answers(groups, 200, json!({"results": [{"name": "web"}]}));
    assert!(client.has_group("a", &runner, 7, "web").await.unwrap());
    controller.answers(groups, 200, json!({"results": []}));
    assert!(!client.has_group("a", &runner, 7, "web").await.unwrap());

    controller.answers(groups, 200, json!({}));
    let error = client.has_group("a", &runner, 7, "web").await.unwrap_err();
    assert_eq!(error, "the list of groups has no results");
    let error = client.has_host("a", &runner, 8, "web01").await.unwrap_err();
    assert!(error.starts_with("HTTP 404"), "{error}");
}

const LAUNCH: &str = "POST job_templates/42/launch/";

#[tokio::test]
async fn a_launch_sends_what_it_was_given_and_nothing_else() {
    let (controller, runner) = controller().await;
    let client = client();
    controller.answers(
        LAUNCH,
        201,
        json!({"job": 9, "ignored_fields": {"limit": "web01"}}),
    );
    let Value::Object(vars) = json!({"days": 7}) else {
        unreachable!()
    };
    let launched = client
        .launch("a", &runner, 42, Some("web01"), &vars)
        .await
        .unwrap();
    assert_eq!(
        launched,
        Launched {
            job_id: 9,
            url: format!("{}/#/jobs/playbook/9/output", controller.url),
            ignored: vec!["limit".to_string()],
        }
    );
    let asked = controller.last();
    assert_eq!(
        asked.json(),
        json!({"limit": "web01", "extra_vars": {"days": 7}})
    );
    assert_eq!(asked.header("content-type"), "application/json");

    // No limit and no variables: neither is named. The id of the answer is the
    // job's when it has no `job`.
    controller.answers(LAUNCH, 201, json!({"id": 10}));
    let launched = client
        .launch("a", &runner, 42, None, &Map::new())
        .await
        .unwrap();
    assert_eq!((launched.job_id, launched.ignored), (10, vec![]));
    assert_eq!(controller.last().json(), json!({}));
}

// What a launch with this runner says when it fails.
async fn failed_launch(runner: &Runner, limit: Option<&str>) -> LaunchError {
    client()
        .launch("a", runner, 42, limit, &Map::new())
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_launch_that_started_nothing_is_refused() {
    let (controller, mut runner) = controller().await;
    controller.answers(LAUNCH, 400, json!({"detail": "Inventory is missing"}));
    let error = failed_launch(&runner, None).await;
    assert_eq!(
        error.to_string(),
        r#"the job did not start: HTTP 400: {"detail":"Inventory is missing"}"#
    );
    assert_eq!(controller.asked().len(), 1);

    // Nothing of what follows gets to the controller.
    let empty = failed_launch(&runner, Some(" ")).await;
    let unresolved = failed_launch(&controller.runner("cred-gone"), None).await;
    let no_field = failed_launch(&controller.runner("cred-empty"), None).await;
    runner.tls = Some(Tls {
        // A file, and no certificate.
        ca_file: Some(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").to_string()),
        ..Tls::default()
    });
    let no_client = failed_launch(&runner, None).await;
    for (error, why) in [
        (empty, "every host"),
        (unresolved, "the runner's credential could not be read"),
        (no_field, "has no 'username' field"),
        (no_client, "tls.ca_file"),
    ] {
        assert!(
            matches!(&error, LaunchError::Refused(e) if e.contains(why)),
            "{error:?}"
        );
    }
    assert_eq!(controller.asked().len(), 1);
}

#[tokio::test]
async fn a_launch_with_no_clear_answer_may_have_started() {
    let (controller, mut runner) = controller().await;
    for (status, body, why) in [
        (502, "Bad gateway", "HTTP 502: Bad gateway"),
        (200, "<html>", "not JSON"),
        (201, "{}", "the answer names no job"),
        (201, "", "the answer names no job"),
    ] {
        controller.answers(LAUNCH, status, body);
        let error = failed_launch(&runner, None).await;
        assert!(
            matches!(&error, LaunchError::Unknown(e) if e.contains(why)),
            "{error:?}"
        );
        assert!(error.to_string().starts_with("the job may have started: "));
    }
    // A port that nobody listens on any more. That it was never reached is not
    // told apart from an answer that got lost.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    runner.url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let error = failed_launch(&runner, None).await;
    assert!(matches!(error, LaunchError::Unknown(_)), "{error:?}");
}

#[tokio::test]
async fn a_job_is_followed_to_its_end() {
    let (controller, runner) = controller().await;
    let client = client();
    for (status, finished, ok) in [
        ("running", false, false),
        ("successful", true, true),
        ("failed", true, false),
        ("error", true, false),
        ("canceled", true, false),
    ] {
        controller.answers("GET jobs/9/", 200, json!({"id": 9, "status": status}));
        assert_eq!(
            client.job("a", &runner, 9).await.unwrap(),
            JobState {
                status: status.to_string(),
                finished,
                ok
            }
        );
    }
    controller.answers("GET jobs/9/", 200, json!({"id": 9}));
    let error = client.job("a", &runner, 9).await.unwrap_err();
    assert_eq!(error, "the job has no status");
}

#[tokio::test]
async fn the_end_of_the_output_is_read_as_text() {
    let (controller, runner) = controller().await;
    let client = client();
    let stdout = "GET jobs/9/stdout/?format=txt";
    controller.answers(stdout, 200, "PLAY [all]\r\nok: [web01]\r\n");
    let whole = client.output("a", &runner, 9, 4096).await.unwrap();
    assert_eq!(whole, "PLAY [all]\r\nok: [web01]\r\n");
    let end = client.output("a", &runner, 9, 9).await.unwrap();
    assert_eq!(end, "[web01]\r\n");
    // A controller answers 406 to who asks for text and only takes JSON.
    assert_eq!(controller.last().header("accept"), "*/*");

    // Of a longer one, http-rs keeps the start: that is not its end.
    controller.answers(stdout, 200, "x".repeat(1024 * 1024 + 1));
    let error = client.output("a", &runner, 9, 9).await.unwrap_err();
    assert!(error.contains("too long"), "{error}");
    let error = client.output("a", &runner, 8, 9).await.unwrap_err();
    assert!(error.starts_with("HTTP 404"), "{error}");
}

#[tokio::test]
async fn a_job_is_stopped() {
    let (controller, runner) = controller().await;
    let client = client();
    controller.answers("POST jobs/9/cancel/", 202, "");
    client.cancel("a", &runner, 9).await.unwrap();
    assert_eq!(controller.last().what, "POST /api/v2/jobs/9/cancel/");
    controller.answers("POST jobs/9/cancel/", 405, json!({"detail": "It ended"}));
    let error = client.cancel("a", &runner, 9).await.unwrap_err();
    assert!(error.starts_with("HTTP 405"), "{error}");
}
