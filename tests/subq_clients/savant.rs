use super::MockServer;
use super::Reply;
use super::ack;
use super::logged_in;
use facet_value::Value;
use facet_value::value;
use reqwest::Client;
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::config::CredentialCacheMode;
use teamy_zerogrep::credentials::AuthSessionStore;
use teamy_zerogrep::credentials::CredentialError;
use teamy_zerogrep::credentials::EnvSubqCredentialProvider;
use teamy_zerogrep::domain::ReasoningEffort;
use teamy_zerogrep::packer::TokenCounter;
use teamy_zerogrep::session::Ledger;
use teamy_zerogrep::session::Message;
use teamy_zerogrep::subq::BigCallGate;
use teamy_zerogrep::subq::FORBIDDEN_MODEL_ALIASES;
use teamy_zerogrep::subq::FORBIDDEN_SAVANT_PARAMS;
use teamy_zerogrep::subq::SavantClient;
use teamy_zerogrep::subq::SavantClientConfig;
use teamy_zerogrep::subq::SavantLedgerEntry;
use teamy_zerogrep::subq::SavantRequest;
use teamy_zerogrep::subq::SavantUsage;
use teamy_zerogrep::subq::SubqError;
use teamy_zerogrep::subq::TpmPacer;
use teamy_zerogrep::subq::assert_strict_schema;
use teamy_zerogrep::subq::derive_prompt_cache_key;
use teamy_zerogrep::subq::json_schema_format;
use teamy_zerogrep::subq::parse_json_content;
use teamy_zerogrep::subq::savant_cost_usd;
use tokio::sync::Notify;
use tokio::time::timeout;

const BOUND: Duration = Duration::from_secs(3);

fn request() -> SavantRequest {
    SavantRequest {
        messages: vec![Message {
            role: "user".into(),
            content: "private question".into(),
        }],
        est_input_tokens: Some(97),
        ..SavantRequest::default()
    }
}

fn policy(server: &MockServer) -> SavantClientConfig {
    SavantClientConfig {
        base_url: server.base_url.clone(),
        retry_base_s: 0.001,
        retry_max_s: 0.003,
        retry_max_attempts: 4,
        concurrent_limit_max_wait_s: 0.001,
        busy_limit_max_wait_s: 0.001,
        concurrent_delay_s: 0.001,
        busy_delay_s: 0.001,
        early_close_grace_s: 0.025,
        ..SavantClientConfig::default()
    }
}

fn client(
    config: SavantClientConfig,
    auth: Arc<AuthSessionStore>,
) -> Result<SavantClient, SubqError> {
    SavantClient::new(
        Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?,
        config,
        auth,
        Arc::new(TpmPacer::new(100_000, 65.0)),
        Arc::new(BigCallGate::new(
            "savant-tests",
            std::env::temp_dir(),
            100_000,
        )),
        TokenCounter::default(),
    )
}

async fn connected(
    replies: Vec<Reply>,
    scope: &CancellationScope,
) -> eyre::Result<(MockServer, SavantClient)> {
    let server = MockServer::start(replies).await?;
    let savant = client(policy(&server), logged_in(scope).await?)?;
    Ok((server, savant))
}

fn schema() -> Value {
    value!({"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"],"additionalProperties":false})
}

#[test]
fn strict_schema_and_json_recovery() -> eyre::Result<()> {
    let valid = schema();
    let nested = |child: Value| value!({"type":"object","properties":{"x":(child)},"required":["x"],"additionalProperties":false});
    let array = value!({"type":"array","items":(valid.clone())});
    assert_strict_schema(&nested(array.clone()))?;
    assert_eq!(
        json_schema_format("ack", valid.clone())?,
        value!({"type":"json_schema","json_schema":{"name":"ack","strict":true,"schema":(valid)}})
    );
    for bad in [
        array,
        value!({"type":"string"}),
        value!({"type":"object","properties":{},"required":[]}),
        value!({"type":"object","properties":{"x":{}},"required":[],"additionalProperties":false}),
        value!({"type":"object","properties":{"x":{}},"required":["y"],"additionalProperties":false}),
        value!({"type":"object","properties":{"x":{}},"required":["x","x"],"additionalProperties":false}),
        nested(value!({"type":"array","items":{"type":["object","null"]}})),
        nested(value!({"anyOf":[{"type":"string","format":"date-time"}]})),
        nested(value!({"oneOf":[{"type":"string","format":"date"}]})),
        nested(value!({"allOf":[{"type":"string","format":"time"}]})),
    ] {
        assert!(matches!(
            json_schema_format("bad", bad),
            Err(SubqError::Config(_))
        ));
    }
    for text in [
        r#"{"ok":true}"#,
        "ignore {this} ```json\n{\"ok\":true}\n``` end",
        r#"Here is {"ok":true} as requested."#,
    ] {
        assert_eq!(parse_json_content(text)?, value!({"ok":true}));
    }
    for text in ["[]", "no JSON", "{invalid}"] {
        assert!(matches!(parse_json_content(text), Err(SubqError::Parse(_))));
    }
    Ok(())
}

#[tokio::test]
async fn savant_rejects_invalid_payloads_before_dispatch() -> eyre::Result<()> {
    let server = MockServer::start(vec![]).await?;
    let auth = Arc::new(AuthSessionStore::default());
    for &alias in FORBIDDEN_MODEL_ALIASES {
        let config = SavantClientConfig {
            model: alias.into(),
            ..policy(&server)
        };
        assert!(matches!(
            client(config, Arc::clone(&auth)),
            Err(SubqError::Config(_))
        ));
    }
    let savant = client(policy(&server), auth)?;
    for key in FORBIDDEN_SAVANT_PARAMS
        .iter()
        .copied()
        .chain(["model", "n", "temperature"])
    {
        let mut invalid = request();
        invalid.extra.insert(key.to_owned(), value!(true));
        assert!(matches!(
            savant.build_payload(&invalid),
            Err(SubqError::Config(_))
        ));
    }
    for invalid in [
        SavantRequest {
            temperature: Some(0.7),
            ..request()
        },
        SavantRequest { n: 0, ..request() },
        SavantRequest { n: 9, ..request() },
        SavantRequest {
            n: 3,
            target_valid: Some(4),
            ..request()
        },
        SavantRequest {
            response_format: Some(
                value!({"type":"json_schema","json_schema":{"strict":true,"schema":{"type":"object"}}}),
            ),
            ..request()
        },
    ] {
        assert!(matches!(
            savant.build_payload(&invalid),
            Err(SubqError::Config(_))
        ));
    }

    let mut valid = SavantRequest {
        n: 8,
        max_tokens: 1,
        stream: true,
        temperature: Some(1.0),
        reasoning_effort: ReasoningEffort::Max,
        response_format: Some(json_schema_format("ack", schema())?),
        ..request()
    };
    valid.messages.insert(
        0,
        Message {
            role: "system".into(),
            content: "a".repeat(2_047),
        },
    );
    valid.messages.insert(
        1,
        Message {
            role: "user".into(),
            content: "é".into(),
        },
    );
    let expected = "zg:08222dea0ff4fd4476842fd5";
    assert_eq!(
        derive_prompt_cache_key(&valid.messages, 2_048).as_deref(),
        Some(expected)
    );
    assert_eq!(derive_prompt_cache_key(&valid.messages, 2_049), None);
    valid.messages[2].content = "changed question".into();
    let payload = savant.build_payload(&valid)?;
    let object = payload.as_object().unwrap();
    assert_eq!(object["model"], value!("subq-savant-1.5"));
    assert_eq!(object["prompt_cache_key"], Value::from(expected));
    assert_eq!(object["max_tokens"], value!(20000));
    assert_eq!(object["n"], value!(8));
    assert_eq!(object["temperature"], value!(1));
    assert_eq!(object["reasoning_effort"], value!("max"));
    assert_eq!(object["stream_options"], value!({"include_usage":true}));
    assert!(server.requests().is_empty());
    Ok(())
}

const STREAM: &str = concat!(
    ": heartbeat\r\n\r\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"dé\"}}]}\r\n\r\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"jà\",\"content\":\"hel\"}}]}\n\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo🌍\"},\"finish_reason\":\"stop\"}]}\n\n",
    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":40,\"prompt_tokens_details\":{\"cached_tokens\":12},\"completion_tokens\":15,\"completion_tokens_details\":{\"reasoning_tokens\":8}}}\n\n",
    "data: [DONE]\n\n",
);

#[tokio::test]
async fn parses_plain_and_split_sse_replies_and_fetches_a_fresh_key() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let server = MockServer::start(vec![ack(60, 11), Reply::stream(STREAM)]).await?;
            let auth = logged_in(&scope).await?;
            let savant = client(policy(&server), Arc::clone(&auth))?;
            let plain = savant.complete(request(), None, &scope).await?;
            assert_eq!(plain.content, r#"{"ok":true}"#);
            assert!(!plain.streamed && plain.ttft_s.is_none());
            assert_eq!(plain.usage.prompt_tokens, 60);
            assert_eq!(plain.usage.cached_tokens, 11);
            auth.logout().await;
            let error = savant.complete(request(), None, &scope).await.unwrap_err();
            assert!(matches!(
                error,
                SubqError::Auth(CredentialError::NotLoggedIn)
            ));
            auth.login(
                &EnvSubqCredentialProvider::new(|| Ok("refreshed".into())),
                CredentialCacheMode::ProcessSession,
                &scope,
            )
            .await?;

            let streamed = SavantRequest {
                stream: true,
                prompt_cache_key: Some("zg:explicit".into()),
                ..request()
            };
            let result = savant.complete(streamed, None, &scope).await?;
            assert_eq!(result.content, "hello🌍");
            assert_eq!(result.reasoning_chars, 4);
            assert_eq!(result.finish_reason.as_deref(), Some("stop"));
            assert!(result.streamed && result.ttft_s.is_some());
            assert_eq!(
                result.usage,
                SavantUsage {
                    prompt_tokens: 40,
                    cached_tokens: 12,
                    completion_tokens: 15,
                    reasoning_tokens: 8
                }
            );
            assert!((result.cost_usd - savant_cost_usd(40, 12, 15)).abs() < f64::EPSILON);

            let sent = server.requests();
            assert_eq!(sent.len(), 2);
            assert_eq!(sent[0].path, "/v1/chat/completions");
            assert_eq!(sent[0].authorization, "Bearer test-key");
            assert_eq!(sent[1].authorization, "Bearer refreshed");
            let plain_body = sent[0].body.as_object().unwrap();
            assert!(plain_body.get("temperature").is_none() && plain_body.get("stream").is_none());
            let streamed_body = sent[1].body.as_object().unwrap();
            assert_eq!(streamed_body["stream"], value!(true));
            assert_eq!(streamed_body["prompt_cache_key"], value!("zg:explicit"));
            assert_eq!(
                streamed_body["stream_options"],
                value!({"include_usage":true})
            );
            Ok(())
        })
        .await
}

#[tokio::test]
async fn missing_done_retries_even_after_valid_json_and_respects_attempt_limit() -> eyre::Result<()>
{
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let event = concat!(
                r#"data: {"choices":[{"delta":{"content":"{\"ok\":true}"},"finish_reason":"stop"}]}"#,
                "\n\n"
            );
            let server = MockServer::start(vec![
                Reply::stream(event),
                Reply::stream(event),
                Reply::stream(event),
                Reply::stream(&format!("{event}data: [DONE]\n\n")),
            ])
            .await?;
            let config = SavantClientConfig {
                retry_max_attempts: 2,
                ..policy(&server)
            };
            let savant = client(config, logged_in(&scope).await?)?;
            let streamed = SavantRequest {
                stream: true,
                response_format: Some(json_schema_format("ack", schema())?),
                ..request()
            };
            let error = savant.complete(streamed.clone(), None, &scope).await.unwrap_err();
            assert!(matches!(error, SubqError::StreamIncomplete));
            assert_eq!(error.to_string(), "Savant SSE stream ended before [DONE]");
            assert_eq!(server.requests().len(), 2);

            let result = savant.complete(streamed, None, &scope).await?;
            assert_eq!(result.attempts, 2);
            assert_eq!(result.parsed, Some(value!({"ok":true})));
            assert_eq!(server.requests().len(), 4);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn done_at_eof_without_trailing_newline_completes_stream() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let (server, savant) =
                connected(vec![Reply::stream(STREAM.trim_end())], &scope).await?;
            let streamed = SavantRequest {
                stream: true,
                ..request()
            };
            let result = savant.complete(streamed, None, &scope).await?;
            assert_eq!(result.content, "hello🌍");
            assert_eq!(server.requests().len(), 1);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn stream_rejection_falls_back_and_counts_both_posts() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            for status in [400, 422] {
                let (server, savant) = connected(
                    vec![Reply::json(status, "stream is unsupported"), ack(42, 0)],
                    &scope,
                )
                .await?;
                let result = savant
                    .complete(
                        SavantRequest {
                            stream: true,
                            ..request()
                        },
                        None,
                        &scope,
                    )
                    .await?;
                assert!(!result.streamed && result.ttft_s.is_none());
                assert_eq!(result.attempts, 2);
                let sent = server.requests();
                assert_eq!(sent.len(), 2);
                assert_eq!(sent[0].body.as_object().unwrap()["stream"], value!(true));
                let retry = sent[1].body.as_object().unwrap();
                assert!(retry.get("stream").is_none() && retry.get("stream_options").is_none());
            }
            Ok(())
        })
        .await
}

const TWO_STOPS: &str = concat!(
    "data: {\"choices\":[{\"index\":2,\"delta\":{\"content\":\"second\"},\"finish_reason\":\"stop\"}]}\n\n",
    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"first\"},\"finish_reason\":\"stop\"}]}\n\n",
);

#[tokio::test]
async fn target_valid_closes_a_stalled_stream_without_done_and_bills_once() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let closed = Arc::new(Notify::new());
            let (server, savant) =
                connected(vec![Reply::stream(TWO_STOPS).stall(&closed)], &scope).await?;
            let dir = tempfile::tempdir()?;
            let ledger = Ledger::new(dir.path());
            let batch = SavantRequest {
                n: 3,
                target_valid: Some(2),
                ..request()
            };
            let result =
                timeout(BOUND, savant.complete_many(batch, Some(&ledger), &scope)).await??;
            timeout(BOUND, closed.notified()).await?;
            assert!(result.early_closed && result.streamed);
            assert_eq!(result.results.len(), 2);
            assert_eq!(result.results[0].content, "first");
            assert_eq!(result.results[1].choice_index, 2);
            assert_eq!(result.usage.prompt_tokens, 97);
            assert_eq!(result.usage.completion_tokens, 2);
            assert!(
                result
                    .results
                    .iter()
                    .all(|r| r.usage == SavantUsage::default())
            );
            assert!((result.cost_usd - savant_cost_usd(97, 0, 2)).abs() < f64::EPSILON);
            let sent = server.requests();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].body.as_object().unwrap()["n"], value!(3));
            let log = fs::read_to_string(dir.path().join("ledger.jsonl"))?;
            assert_eq!(log.lines().count(), 1);
            assert!(!log.contains("private question") && !log.contains("test-key"));
            let entry: SavantLedgerEntry = facet_json::from_str(log.trim())?;
            assert!(entry.early_closed);
            assert_eq!((entry.n, entry.prompt_tokens), (3, 97));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn usage_arriving_during_the_grace_period_replaces_the_estimate() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let tail = "data: {\"usage\":{\"prompt_tokens\":55,\"completion_tokens\":16}}\n\ndata: [DONE]\n\n";
            let server = MockServer::start(vec![Reply::stream(&format!("{TWO_STOPS}{tail}"))]).await?;
            let config = SavantClientConfig { early_close_grace_s: 2.0, ..policy(&server) };
            let savant = client(config, logged_in(&scope).await?)?;
            let batch = SavantRequest { n: 3, target_valid: Some(2), ..request() };
            let result = savant.complete_many(batch, None, &scope).await?;
            assert!(!result.early_closed);
            assert_eq!(result.usage.prompt_tokens, 55);
            assert_eq!(result.usage.completion_tokens, 16);
            assert_eq!(server.requests().len(), 1);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn queued_large_calls_leave_concurrency_slots_for_small_calls() -> eyre::Result<()> {
    use futures_util::future::join_all;
    use teamy_zerogrep::subq::SAVANT_MAX_CONCURRENCY;
    use uuid::Uuid;

    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let server = MockServer::start(vec![ack(55, 0)]).await?;
            let temp = tempfile::tempdir()?;
            let gate = Arc::new(BigCallGate::new(
                Uuid::new_v4().to_string(),
                temp.path().into(),
                100,
            ));
            let _held = gate.acquire(100, &scope).await?;
            let pacer = Arc::new(TpmPacer::new(100_000, 65.0));
            let savant = SavantClient::new(
                Client::new(),
                policy(&server),
                logged_in(&scope).await?,
                Arc::clone(&pacer),
                gate,
                TokenCounter::default(),
            )?;
            let queued = join_all((0..SAVANT_MAX_CONCURRENCY).map(|_| {
                let large = SavantRequest {
                    est_input_tokens: Some(100),
                    ..request()
                };
                savant.complete(large, None, &scope)
            }));
            tokio::select! {
                biased;
                _ = queued => {
                    eyre::bail!("large calls bypassed the held gate");
                }
                small = timeout(BOUND, savant.complete(request(), None, &scope)) => {
                    assert_eq!(small??.usage.prompt_tokens, 55);
                }
            }
            assert_eq!(server.requests().len(), 1);
            assert_eq!(pacer.in_window(), 100 * SAVANT_MAX_CONCURRENCY + 55);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn retries_transport_rate_limits_and_server_failures_but_stops_on_client_errors()
-> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let (server, savant) = connected(
                vec![
                    Reply::json(0, ""),
                    Reply::json(429, "rate_limit_exceeded"),
                    Reply::json(503, "unavailable"),
                    ack(5, 0),
                    Reply::json(400, "invalid"),
                    Reply::json(401, "unauthorized"),
                    Reply::json(422, "invalid"),
                ],
                &scope,
            )
            .await?;
            let result = savant.complete(request(), None, &scope).await?;
            assert_eq!(result.attempts, 4);
            assert_eq!(server.requests().len(), 4);
            for expected in [400, 401, 422] {
                let error = savant.complete(request(), None, &scope).await.unwrap_err();
                assert!(error.is_non_retryable());
                assert!(matches!(error,SubqError::Http{status,attempts:1,..} if status==expected));
            }
            assert_eq!(server.requests().len(), 7);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn retry_after_delays_busy_retry_and_concurrent_savant_calls() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let server = MockServer::start(vec![
                Reply::json(429, "model busy").retry_after("0.125"),
                Reply::json(503, "unavailable").retry_after("0.125"),
                ack(5, 0),
                ack(5, 0),
            ])
            .await?;
            let config = SavantClientConfig {
                retry_max_attempts: 1,
                ..policy(&server)
            };
            let savant = client(config, logged_in(&scope).await?)?;
            let call = || savant.complete_many(request(), None, &scope);
            assert!(matches!(
                call().await,
                Err(SubqError::Http {
                    status: 503,
                    attempts: 2,
                    retry_after_s: Some(0.125),
                    ..
                })
            ));
            // The final 503 must still delay other callers sharing this client.
            let (a, b) = tokio::try_join!(call(), call())?;
            assert_eq!((a.attempts, b.attempts), (1, 1));
            let requests = server.requests();
            assert_eq!(requests.len(), 4);
            let cooldown = Duration::from_millis(125);
            assert!(requests[1].received_at - requests[0].received_at >= cooldown);
            assert!(requests[2].received_at - requests[1].received_at >= cooldown);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn cancellation_interrupts_another_calls_cooldown_before_dispatch() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let server =
                MockServer::start(vec![Reply::json(429, "busy").retry_after("45")]).await?;
            let config = SavantClientConfig {
                retry_max_attempts: 1,
                ..policy(&server)
            };
            let savant = client(config, logged_in(&scope).await?)?;
            let call = || savant.complete(request(), None, &scope);
            assert!(matches!(
                call().await,
                Err(SubqError::Http { status: 429, .. })
            ));
            let (result, ()) = timeout(BOUND, async {
                tokio::join!(biased;
                    call(),
                    async { scope.request_cancel("cancel while cooling down"); }
                )
            })
            .await?;
            assert!(matches!(result, Err(SubqError::Cancelled)));
            assert_eq!(server.requests().len(), 1);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn concurrent_input_and_busy_waits_have_independent_finite_budgets() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let concurrent = || Reply::json(429, "Concurrent input tokens exceeded");
            let busy = || Reply::json(429, r#"{"code":"model_rejected_request"}"#);
            let server = MockServer::start(vec![
                concurrent(),
                busy(),
                ack(50, 0),
                concurrent(),
                concurrent(),
                busy(),
                busy(),
            ])
            .await?;
            let config = SavantClientConfig {
                retry_max_attempts: 1,
                ..policy(&server)
            };
            let savant = client(config, logged_in(&scope).await?)?;
            let result = timeout(BOUND, savant.complete(request(), None, &scope)).await??;
            assert_eq!(result.attempts, 3);
            assert_eq!(server.requests().len(), 3);
            for is_busy in [false, true] {
                let error = timeout(BOUND, savant.complete(request(), None, &scope))
                    .await?
                    .unwrap_err();
                assert!(matches!(
                    error,
                    SubqError::Http {
                        status: 429,
                        attempts: 2,
                        ..
                    }
                ));
                assert_eq!(error.is_model_busy_limit(), is_busy);
                assert_eq!(error.is_concurrent_input_limit(), !is_busy);
            }
            assert_eq!(server.requests().len(), 7);
            Ok(())
        })
        .await
}

fn answer(content: &str, finish: &str) -> eyre::Result<Reply> {
    let response = value!({"choices":[{"message":{"content":(content)},"finish_reason":(finish)}],
        "usage":{"prompt_tokens":12,"completion_tokens":3}});
    Ok(Reply::json(200, facet_json::to_string(&response)?))
}

#[tokio::test]
async fn empty_length_and_structured_retries_preserve_usage_and_adjust_the_payload()
-> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let (server, savant) = connected(
                vec![
                    answer("", "stop")?,
                    ack(40, 4),
                    answer("incomplete", "length")?,
                    ack(40, 4),
                    answer("malformed", "stop")?,
                    ack(40, 4),
                ],
                &scope,
            )
            .await?;
            let empty = savant.complete(request(), None, &scope).await?;
            let length = savant
                .complete(
                    SavantRequest {
                        max_tokens: 5,
                        ..request()
                    },
                    None,
                    &scope,
                )
                .await?;
            let structured = SavantRequest {
                response_format: Some(json_schema_format("ack", schema())?),
                ..request()
            };
            let parsed = savant.complete(structured, None, &scope).await?;
            assert_eq!(parsed.parsed, Some(value!({"ok":true})));
            for result in [empty, length, parsed] {
                assert_eq!(result.attempts, 2);
                assert_eq!(result.usage.prompt_tokens, 52);
                assert_eq!(result.usage.completion_tokens, 13);
                assert!((result.cost_usd - savant_cost_usd(52, 4, 13)).abs() < f64::EPSILON);
            }
            let sent = server.requests();
            assert_eq!(sent.len(), 6);
            let payload = |i: usize| sent[i].body.as_object().unwrap();
            assert_eq!(payload(0)["reasoning_effort"], value!("high"));
            assert_eq!(payload(1)["reasoning_effort"], value!("low"));
            assert_eq!(payload(1)["max_tokens"], payload(0)["max_tokens"]);
            assert_eq!(payload(2)["max_tokens"], value!(20000));
            assert_eq!(payload(3)["max_tokens"], value!(30000));
            assert_eq!(payload(4)["response_format"], payload(5)["response_format"]);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn reasoning_only_length_grows_budget_without_reducing_effort() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let truncated = || Reply::json(
                200,
                r#"{"choices":[{"message":{"content":null,"reasoning":"thinking..."},"finish_reason":"length"}]}"#,
            );
            let (server, savant) = connected(vec![truncated(), ack(40, 4), truncated()], &scope).await?;
            let result = savant.complete(request(), None, &scope).await?;
            assert_eq!(result.content, r#"{"ok":true}"#);
            assert_eq!(result.attempts, 2);
            let sent = server.requests();
            assert_eq!(sent.len(), 2);
            let first = sent[0].body.as_object().unwrap();
            let retry = sent[1].body.as_object().unwrap();
            assert_eq!(first["max_tokens"], value!(24000));
            assert_eq!(retry["max_tokens"], value!(36000));
            assert_eq!(first["reasoning_effort"], value!("high"));
            assert_eq!(retry["reasoning_effort"], value!("high"));

            let batch = savant.complete_many(request(), None, &scope).await?;
            assert_eq!(batch.errors, ["choice 0: truncated"]);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn failed_recovery_counts_every_post_across_batches() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let (server, savant) = connected(
                vec![
                    answer("partial", "length")?,
                    Reply::json(429, "model busy"),
                    Reply::json(422, "invalid model"),
                ],
                &scope,
            )
            .await?;
            let error = savant.complete(request(), None, &scope).await.unwrap_err();
            assert!(
                matches!(
                    error,
                    SubqError::Http {
                        status: 422,
                        attempts: 3,
                        ..
                    }
                ),
                "{error:?}"
            );
            assert_eq!(server.requests().len(), 3);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn truncation_retries_are_bounded() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let (server, savant) = connected(
                vec![
                    answer("", "stop")?,
                    answer("", "stop")?,
                    answer("partial", "length")?,
                    answer("partial", "length")?,
                    answer("partial", "length")?,
                    answer("partial", "length")?,
                    answer("partial", "length")?,
                ],
                &scope,
            )
            .await?;
            for (budget, count) in [(24_000, 2), (20_000, 5), (80_000, 7)] {
                let error = savant
                    .complete(
                        SavantRequest {
                            max_tokens: budget,
                            ..request()
                        },
                        None,
                        &scope,
                    )
                    .await
                    .unwrap_err();
                assert!(matches!(error, SubqError::Truncated));
                assert_eq!(server.requests().len(), count);
            }
            let sent = server.requests();
            assert_eq!(
                sent[4].body.as_object().unwrap()["max_tokens"],
                value!(45000)
            );
            assert_eq!(
                sent[6].body.as_object().unwrap()["max_tokens"],
                value!(96000)
            );
            Ok(())
        })
        .await
}

#[tokio::test]
async fn deadline_interrupts_silent_and_stalled_reasoning_streams() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            for (stream, expected_reasoning_chars) in [
                ("", 0),
                (
                    "data: {\"choices\":[{\"delta\":{\"reasoning\":\"unfinished\"}}]}\n\n",
                    10,
                ),
            ] {
                let closed = Arc::new(Notify::new());
                let (server, savant) =
                    connected(vec![Reply::stream(stream).stall(&closed)], &scope).await?;
                let timed = SavantRequest {
                    deadline_s: Some(0.2),
                    ..request()
                };
                let error = timeout(BOUND, savant.complete(timed, None, &scope))
                    .await?
                    .unwrap_err();
                assert!(
                    matches!(
                        error,
                        SubqError::Deadline {
                            received_headers: true,
                            reasoning_chars,
                            content_chars: 0,
                            ..
                        } if reasoning_chars == expected_reasoning_chars
                    ),
                    "unexpected error: {error}"
                );
                timeout(BOUND, closed.notified()).await?;
                assert_eq!(server.requests().len(), 1);
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn deadline_allows_actively_streaming_reasoning_past_initial_window() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            // Stream 5 reasoning chunks spaced 80ms apart (400ms total > 200ms stall deadline)
            // before delivering the final content and [DONE]. Active reasoning must not be killed.
            let chunks = vec![
                "data: {\"choices\":[{\"delta\":{\"reasoning\":\"step 1 \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"reasoning\":\"step 2 \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"reasoning\":\"step 3 \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"reasoning\":\"step 4 \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"reasoning\":\"step 5 \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"ok\\\":true}\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ];
            let (server, savant) = connected(
                vec![Reply::stream_chunks(chunks, Duration::from_millis(80))],
                &scope,
            )
            .await?;
            let timed = SavantRequest {
                deadline_s: Some(0.2),
                ..request()
            };
            let result = timeout(BOUND, savant.complete(timed, None, &scope)).await??;
            assert_eq!(result.content, "{\"ok\":true}");
            assert_eq!(result.reasoning_chars, 35);
            assert!(result.ttft_s.is_some());
            assert_eq!(server.requests().len(), 1);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn deadline_still_interrupts_heartbeat_only_streams() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let closed = Arc::new(Notify::new());
            let chunks = vec![
                ": heartbeat\r\n\r\n",
                ": heartbeat\r\n\r\n",
                ": heartbeat\r\n\r\n",
                ": heartbeat\r\n\r\n",
            ];
            let (server, savant) = connected(
                vec![Reply::stream_chunks(chunks, Duration::from_millis(80)).stall(&closed)],
                &scope,
            )
            .await?;
            let timed = SavantRequest {
                deadline_s: Some(0.2),
                ..request()
            };
            let error = timeout(BOUND, savant.complete(timed, None, &scope))
                .await?
                .unwrap_err();
            assert!(
                matches!(
                    error,
                    SubqError::Deadline {
                        received_headers: true,
                        reasoning_chars: 0,
                        content_chars: 0,
                        ..
                    }
                ),
                "unexpected error: {error}"
            );
            timeout(BOUND, closed.notified()).await?;
            assert_eq!(server.requests().len(), 1);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn cancellation_drops_a_silent_connection() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let closed = Arc::new(Notify::new());
            let (server, savant) =
                connected(vec![Reply::stream("").stall(&closed)], &scope).await?;
            let streamed = SavantRequest {
                stream: true,
                ..request()
            };
            let (result, ()) = timeout(BOUND, async {
                tokio::join!(savant.complete(streamed, None, &scope), async {
                    server.received.notified().await;
                    scope.request_cancel("cancel silent stream");
                })
            })
            .await?;
            assert!(matches!(result, Err(SubqError::Cancelled)));
            timeout(BOUND, closed.notified()).await?;
            Ok(())
        })
        .await
}

#[tokio::test]
async fn hedge_still_has_time_to_answer_after_a_primary_deadline() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let closed = Arc::new(Notify::new());
            let (server, savant) = connected(
                vec![Reply::stream("").stall(&closed), Reply::stream(STREAM)],
                &scope,
            )
            .await?;
            let timed = SavantRequest {
                deadline_s: Some(0.2),
                ..request()
            };
            let result =
                timeout(BOUND, savant.hedged_complete(timed, 10.0, None, &scope)).await??;
            assert_eq!(result.content, "hello🌍");
            assert_eq!(server.requests().len(), 2);
            timeout(BOUND, closed.notified()).await?;
            Ok(())
        })
        .await
}

#[tokio::test]
async fn hedge_cancels_the_losing_stream_and_propagates_non_retryable_errors() -> eyre::Result<()> {
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let closed = Arc::new(Notify::new());
            let (server, savant) = connected(
                vec![
                    Reply::stream("").stall(&closed),
                    Reply::stream(STREAM),
                    Reply::json(401, "unauthorized"),
                ],
                &scope,
            )
            .await?;
            let winner =
                timeout(BOUND, savant.hedged_complete(request(), 0.05, None, &scope)).await??;
            assert_eq!(winner.content, "hello🌍");
            timeout(BOUND, closed.notified()).await?;
            assert!(!scope.is_cancelled());
            let calls = server.requests();
            assert_eq!(calls.len(), 2);
            assert!(
                calls
                    .iter()
                    .all(|c| c.body.as_object().unwrap()["stream"] == value!(true))
            );
            let error = timeout(BOUND, savant.hedged_complete(request(), 10.0, None, &scope))
                .await?
                .unwrap_err();
            assert!(matches!(error, SubqError::Http { status: 401, .. }));
            assert_eq!(server.requests().len(), 3);
            Ok(())
        })
        .await
}
