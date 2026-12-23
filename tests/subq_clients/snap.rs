use super::MockServer;
use super::Reply;
use super::logged_in;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;
use reqwest::Client;
use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::credentials::CredentialError;
use teamy_zerogrep::index::FileOutline;
use teamy_zerogrep::index::outline_file;
use teamy_zerogrep::operations::SnapSweeper;
use teamy_zerogrep::session::Ledger;
use teamy_zerogrep::subq::RETRY_MAX_ATTEMPTS;
use teamy_zerogrep::subq::SNAP_MAX_QUESTIONS;
use teamy_zerogrep::subq::SnapAnswer;
use teamy_zerogrep::subq::SnapClient;
use teamy_zerogrep::subq::SnapLedgerEntry;
use teamy_zerogrep::subq::SnapQuestion;
use teamy_zerogrep::subq::SubqError;
use teamy_zerogrep::subq::compact_state;
use teamy_zerogrep::subq::constants::snap_cost_usd;
use teamy_zerogrep::subq::parse_answer;

#[test]
fn tagged_and_untagged_answers() -> eyre::Result<()> {
    let answers = [
        (
            "noul",
            value!({"noul":0.75}),
            SnapAnswer::Noul { noul: 0.75 },
        ),
        (
            "choice",
            value!({"choice":"b","probabilities":{"a":0.25,"b":0.75},"confidence":0.75}),
            SnapAnswer::Choice {
                choice: "b".into(),
                probabilities: BTreeMap::from([("a".into(), 0.25), ("b".into(), 0.75)]),
                confidence: Some(0.75),
            },
        ),
        (
            "score",
            value!({"score":1.75,"legend":{"1":"low","2":"high"},"confidence":null}),
            SnapAnswer::Score {
                score: 1.75,
                legend: BTreeMap::from([("1".into(), "low".into()), ("2".into(), "high".into())]),
                probabilities: BTreeMap::new(),
                confidence: None,
            },
        ),
    ];
    for (kind, mut answer, expected) in answers {
        assert_eq!(parse_answer(&answer)?, expected);
        answer.as_object_mut().unwrap().insert("type", kind);
        assert_eq!(parse_answer(&answer)?, expected);
    }
    let state = value!({"q":"😀é"});
    assert_eq!(compact_state(&state, 100)?, state);
    assert_eq!(
        compact_state(&state, 7)?,
        Value::from("{\"q\":\"😀\n...[truncated]")
    );
    Ok(())
}

fn ranking_outlines() -> BTreeMap<String, FileOutline> {
    ["a.rs", "b.rs"]
        .into_iter()
        .map(|path| (path.to_owned(), outline_file(path, "fn f() {}")))
        .collect()
}

#[tokio::test]
async fn sweeper_stops_after_one_permanent_rejection() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let outlines = ranking_outlines();
            for (expected, message) in [
                (422, "unknown decision model"),
                (400, "invalid payload schema"),
                (401, "unauthorized"),
                (403, "forbidden"),
                (404, "not found"),
            ] {
                let server = MockServer::start(vec![Reply::json(expected, message)]).await?;
                let client =
                    SnapClient::new(Client::new(), &server.base_url, logged_in(&c).await?)?;
                let result = SnapSweeper::new(&client)
                    .rank_files("task", &outlines, "edit?", "yes", "no", "rank", None, &c)
                    .await;
                assert!(matches!(
                    result,
                    Err(SubqError::Http { status, attempts: 1, .. }) if status == expected
                ));
                assert_eq!(server.requests().len(), 1, "{message}");
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn sweeper_splits_size_rejections_and_preserves_question_ids() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let outlines = ranking_outlines();
            for (status, message) in [
                (413, ""),
                (400, "maximum context length exceeded"),
                (422, "Too many questions"),
            ] {
                let server = MockServer::start(vec![
                    Reply::json(status, message),
                    Reply::json(200, r#"{"answers":{"q0":{"noul":0.75}}}"#),
                    Reply::json(200, r#"{"answers":{"q1":{"noul":0.25}}}"#),
                ])
                .await?;
                let client =
                    SnapClient::new(Client::new(), &server.base_url, logged_in(&c).await?)?;
                let (scores, usage) = SnapSweeper::new(&client)
                    .rank_files("task", &outlines, "edit?", "yes", "no", "rank", None, &c)
                    .await?;
                assert_eq!(server.requests().len(), 3);
                assert!(usage.errors.is_empty(), "{:?}", usage.errors);
                assert_eq!(
                    scores,
                    BTreeMap::from([("a.rs".into(), 0.75), ("b.rs".into(), 0.25)])
                );
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn choice_rerank_propagates_permanent_rejections() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![Reply::json(403, "forbidden")]).await?;
            let client = SnapClient::new(Client::new(), &server.base_url, logged_in(&c).await?)?;
            let pool = ["a.rs", "b.rs", "c.rs", "d.rs"].map(str::to_owned);
            let result = SnapSweeper::new(&client)
                .choice_rerank("task", &pool, &ranking_outlines(), "choice", None, &c)
                .await;
            assert!(matches!(result, Err(SubqError::Http { status: 403, .. })));
            assert_eq!(server.requests().len(), 1);
            Ok(())
        })
        .await
}

fn batch_reply(start: usize, end: usize) -> eyre::Result<Reply> {
    let answers = (start..end)
        .map(|i| (format!("q{i:03}"), value!({"noul":0.5})))
        .collect::<VObject>();
    let response = value!({
        "answers": (answers),
        "usage": {"input_tokens": 100, "output_tokens": 3}
    });
    Ok(Reply::json(200, facet_json::to_string(&response)?))
}

#[tokio::test]
async fn splits_questions_and_records_each_batch() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|scope| async move {
            let server =
                MockServer::start(vec![batch_reply(0, 256)?, batch_reply(256, 300)?]).await?;
            let client =
                SnapClient::new(Client::new(), &server.base_url, logged_in(&scope).await?)?;
            let dir = tempfile::tempdir()?;
            let ledger = Ledger::new(dir.path());
            let state = value!({"code": "private input"});
            let questions = (0..300)
                .map(|i| {
                    (
                        format!("q{i:03}"),
                        SnapQuestion::noul("present", "yes", "no"),
                    )
                })
                .collect();
            let result = client
                .decide(&state, &questions, Some("split"), Some(&ledger), &scope)
                .await?;
            assert_eq!(result.calls, 2);
            assert_eq!(result.answers.len(), 300);
            assert_eq!(result.noul("q299"), Some(0.5));
            assert_eq!((result.input_tokens, result.output_tokens), (200, 6));
            assert!((result.cost_usd - snap_cost_usd(200, 6)).abs() < f64::EPSILON);
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            let log = fs::read_to_string(dir.path().join("ledger.jsonl"))?;
            assert!(!log.contains("private input") && !log.contains("test-key"));
            let entries = log
                .lines()
                .map(facet_json::from_str::<SnapLedgerEntry>)
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(entries.len(), 2);
            for ((request, entry), size) in requests.iter().zip(&entries).zip([256, 44]) {
                assert_eq!(request.path, "/v1/systemone");
                assert_eq!(request.authorization, "Bearer test-key");
                let payload = request.body.as_object().unwrap();
                assert_eq!(payload["model"], value!("subq-snap-1.3"));
                assert_eq!(payload["store"], value!(false));
                assert_eq!(payload["state"], state);
                assert_eq!(payload["questions"].as_object().unwrap().len(), size);
                assert_eq!(entry.questions, size);
                assert_eq!(entry.tag.as_deref(), Some("split"));
                assert_eq!(entry.attempts, 1);
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn retry_after_delays_retry_and_concurrent_snap_calls() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let mut replies = vec![Reply::json(503, "unavailable").retry_after("0.125")];
            replies.extend((1..RETRY_MAX_ATTEMPTS - 1).map(|_| Reply::json(503, "unavailable")));
            replies.push(Reply::json(429, "busy").retry_after("0.125"));
            replies.extend([batch_reply(0, 1)?, batch_reply(0, 1)?]);
            let server = MockServer::start(replies).await?;
            let client =
                SnapClient::new(Client::new(), &server.base_url, logged_in(&scope).await?)?
                    .with_retry_base(Duration::ZERO);
            let state = value!("text");
            let questions =
                BTreeMap::from([("q000".into(), SnapQuestion::noul("present", "yes", "no"))]);
            let call = || client.decide(&state, &questions, None, None, &scope);
            assert!(matches!(
                call().await,
                Err(SubqError::Http {
                    status: 429,
                    attempts: RETRY_MAX_ATTEMPTS,
                    retry_after_s: Some(0.125),
                    ..
                })
            ));
            tokio::try_join!(call(), call())?;
            let requests = server.requests();
            assert_eq!(requests.len(), RETRY_MAX_ATTEMPTS + 2);
            for index in [1, RETRY_MAX_ATTEMPTS] {
                let elapsed = requests[index].received_at - requests[index - 1].received_at;
                assert!(elapsed >= Duration::from_millis(125));
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn retry_policy_missing_answers_and_logout() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|scope| async move {
            let server = MockServer::start(vec![
                Reply::json(0, ""),
                Reply::json(429, "{}"),
                Reply::json(503, "{}"),
                Reply::json(501, "{}"),
                batch_reply(0, 1)?,
                Reply::json(400, "{}"),
                Reply::json(200, r#"{"answers":{"other":{"noul":0.5}}}"#),
            ])
            .await?;
            let auth = logged_in(&scope).await?;
            let make_client =
                || SnapClient::new(Client::new(), &server.base_url, Arc::clone(&auth));
            make_client()?.with_model("subq-snap-latest").unwrap_err();
            let client = make_client()?.with_retry_base(Duration::from_millis(1));
            let state = value!("text");
            let questions =
                BTreeMap::from([("q000".into(), SnapQuestion::noul("present", "yes", "no"))]);
            let call = || client.decide(&state, &questions, None, None, &scope);
            assert_eq!(call().await?.noul("q000"), Some(0.5));
            assert_eq!(server.requests().len(), 5);
            assert!(matches!(
                call().await,
                Err(SubqError::Http {
                    status: 400,
                    attempts: 1,
                    ..
                })
            ));
            assert_eq!(server.requests().len(), 6);
            assert!(matches!(call().await, Err(SubqError::Parse(msg)) if msg.contains("q000")));
            auth.logout().await;
            assert!(matches!(
                call().await,
                Err(SubqError::Auth(CredentialError::NotLoggedIn))
            ));
            assert_eq!(server.requests().len(), 7);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn rejects_mismatched_answer_types() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|scope| async move {
            let server = MockServer::start(vec![
                Reply::json(200, r#"{"answers":{"q":{"choice":"a"}}}"#),
                Reply::json(200, r#"{"answers":{"q":{"score":1}}}"#),
                Reply::json(200, r#"{"answers":{"q":{"noul":0.8}}}"#),
            ])
            .await?;
            let client =
                SnapClient::new(Client::new(), &server.base_url, logged_in(&scope).await?)?;
            let options = BTreeMap::from([("a".into(), "one".into()), ("b".into(), "two".into())]);
            for question in [
                SnapQuestion::noul("present", "yes", "no"),
                SnapQuestion::choice("pick", options)?,
                SnapQuestion::score("rate", vec!["low".into(), "high".into()])?,
            ] {
                let questions = BTreeMap::from([("q".into(), question)]);
                assert!(matches!(
                    client.decide(&value!("text"), &questions, None, None, &scope).await,
                    Err(SubqError::Parse(msg)) if msg == "Snap returned wrong answer type for q"
                ));
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn validates_keys_before_sending_any_batch() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|scope| async move {
            let key = "é".repeat(100);
            let answers = VObject::from_iter([(&key, value!({"noul":0.5}))]);
            let body = facet_json::to_string(&value!({"answers": (answers)}))?;
            let server = MockServer::start(vec![Reply::json(200, body)]).await?;
            let client =
                SnapClient::new(Client::new(), &server.base_url, logged_in(&scope).await?)?;
            let question = SnapQuestion::noul("present", "yes", "no");
            for invalid in [String::new(), "z".repeat(101)] {
                let mut questions = (0..SNAP_MAX_QUESTIONS)
                    .map(|i| (format!("q{i}"), question.clone()))
                    .collect::<BTreeMap<_, _>>();
                questions.insert(invalid, question.clone());
                assert!(matches!(
                    client
                        .decide(&value!("text"), &questions, None, None, &scope)
                        .await,
                    Err(SubqError::Config(_))
                ));
            }
            assert!(server.requests().is_empty());
            let questions = BTreeMap::from([(key.clone(), question)]);
            let response = client
                .decide(&value!("text"), &questions, None, None, &scope)
                .await?;
            assert_eq!(response.noul(&key), Some(0.5));
            Ok(())
        })
        .await
}
