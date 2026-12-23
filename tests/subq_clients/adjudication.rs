use super::MockServer;
use super::Reply;
use super::logged_in;
use facet_value::VObject;
use facet_value::value;
use reqwest::Client;
use std::sync::Arc;
use std::time::Duration;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::credentials::CredentialError;
use teamy_zerogrep::operations::VerifiedFinding;
use teamy_zerogrep::subq::RETRY_MAX_ATTEMPTS;
use teamy_zerogrep::subq::SnapClient;
use teamy_zerogrep::subq::SubqError;
use teamy_zerogrep::verify::Adjudicator;

#[tokio::test]
async fn router_ties_confidence_primitive_and_auth() -> eyre::Result<()> {
    CancellationToken::new().cancellable_scope(|c| async move {
        let server = MockServer::start(vec![
            Reply::json(200, r#"{"answers":{"route":{"choice":"local_rg","probabilities":{"local_rg":0.46,"locate":0.26,"sweep":0.28},"confidence":0.46},"primitive":{"choice":"blast_radius"}}}"#),
            Reply::json(200, r#"{"answers":{"route":{"choice":"local_rg","probabilities":{"local_rg":0.50,"locate":0.1,"sweep":0.4}},"primitive":{"choice":"surgical_brief"}}}"#),
            Reply::json(200, r#"{"answers":{"route":{"choice":"savant_ram"},"primitive":{"choice":"git_archaeology"}}}"#),
        ]).await?;
        let auth = logged_in(&c).await?;
        let client = SnapClient::new(Client::new(),&server.base_url,Arc::clone(&auth))?;
        let gate = Adjudicator::default();
        let query = || gate.route_query("where was this defined?", "summary", true, Some(&client), None, &c);
        let tie = query().await?;
        assert_eq!(tie.route, "locate");
        assert!(tie.primitive.is_none() && tie.used_snap);
        let local = query().await?;
        assert_eq!((&*local.route,&*local.fallback), ("local_rg","sweep"));
        let history = query().await?;
        assert_eq!(history.primitive.as_deref(), Some("git_archaeology"));
        auth.logout().await;
        assert!(matches!(query().await, Err(SubqError::Auth(CredentialError::NotLoggedIn))));
        let shape = gate.route_query("`get_user`", "", true, Some(&client), None, &c).await?;
        assert_eq!(shape.route,"local_rg");
        assert_eq!(shape.fallback,"locate");
        assert!(!shape.used_snap);
        let requests = server.requests();
        assert_eq!(requests.len(),3);
        let questions = requests[0].body.as_object().unwrap()["questions"].as_object().unwrap();
        assert_eq!(questions.len(), 2);
        for key in ["route","primitive"] {
            assert_eq!(questions[key].as_object().unwrap()["criteria"].as_object().unwrap().len(),4);
        }
        Ok(())
    }).await
}

#[tokio::test]
async fn transient_failure_escalates_to_savant() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(
                (0..RETRY_MAX_ATTEMPTS)
                    .map(|_| Reply::json(503, "{}"))
                    .collect(),
            )
            .await?;
            let client = SnapClient::new(Client::new(), &server.base_url, logged_in(&c).await?)?
                .with_retry_base(Duration::ZERO);
            let route = Adjudicator::default()
                .route_query("explain this code", "", true, Some(&client), None, &c)
                .await?;
            assert_eq!(route.route, "savant_ram");
            assert_eq!(server.requests().len(), RETRY_MAX_ATTEMPTS);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn adjudication_filters_scores_and_abstains() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![
                Reply::json(
                    200,
                    r#"{"answers":{
                "rel_0":{"noul":0.45},"sup_0":{"noul":0.50},"sev_0":{"score":1.79},
                "rel_1":{"noul":0.44},"sup_1":{"noul":0.9},"sev_1":{"score":0.73},
                "rel_2":{"noul":0.91},"sup_2":{"noul":0.49},"sev_2":{"score":2.92},
                "sufficient_evidence":{"noul":0.38}
            },"usage":{"input_tokens":170}}"#,
                ),
                Reply::json(
                    200,
                    r#"{"answers":{
                "rel_0":{"noul":0.65},"sup_0":{"noul":0.60},
                "rel_1":{"noul":0.61},"sup_1":{"noul":0.8},
                "sufficient_evidence":{"noul":0.1}
            }}"#,
                ),
            ])
            .await?;
            let auth = logged_in(&c).await?;
            let client = SnapClient::new(Client::new(), &server.base_url, Arc::clone(&auth))?;
            let gate = Adjudicator::default();
            let outcome = gate
                .adjudicate_findings(
                    "check task",
                    vec![VerifiedFinding::default(); 3],
                    "check_invariants",
                    true,
                    Some(&client),
                    None,
                    &c,
                )
                .await?;
            assert_eq!((outcome.kept.len(), outcome.dropped.len()), (1, 2));
            assert!(outcome.info.adjudicated && outcome.info.snap_cost_usd > 0.0);
            assert!(outcome.abstain && outcome.abstain_reason.contains("0.38"));
            assert_eq!(outcome.kept[0].severity.as_deref(), Some("High"));
            assert_eq!(outcome.kept[0].severity_score, Some(1.79));
            let query = || {
                gate.adjudicate_findings(
                    "check task",
                    vec![VerifiedFinding::default(); 2],
                    "surgical_brief",
                    false,
                    Some(&client),
                    None,
                    &c,
                )
            };
            let strong = query().await?;
            assert!(!strong.abstain);
            auth.logout().await;
            assert!(matches!(
                query().await,
                Err(SubqError::Auth(CredentialError::NotLoggedIn))
            ));
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            let body = requests[0].body.as_object().unwrap();
            let questions = body["questions"].as_object().unwrap();
            assert_eq!(questions.len(), 10);
            assert_eq!(
                questions["sev_0"].as_object().unwrap()["criteria"],
                value!(["Low", "Medium", "High", "Critical"])
            );
            Ok(())
        })
        .await
}

#[tokio::test]
async fn malformed_decisions_cannot_bypass_adjudication() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![
                Reply::json(
                    200,
                    r#"{"answers":{
                    "rel_0":{"noul":0.9},"sufficient_evidence":{"noul":0.9}
                }}"#,
                ),
                Reply::json(
                    200,
                    r#"{"answers":{
                    "rel_0":{"choice":"yes"},"sup_0":{"noul":0.9},"sufficient_evidence":{"noul":0.9}
                }}"#,
                ),
            ])
            .await?;
            let client = SnapClient::new(Client::new(), &server.base_url, logged_in(&c).await?)?;
            for key in ["sup_0", "rel_0"] {
                let outcome = Adjudicator::default()
                    .adjudicate_findings(
                        "task",
                        vec![VerifiedFinding::default()],
                        "surgical_brief",
                        false,
                        Some(&client),
                        None,
                        &c,
                    )
                    .await;
                assert!(matches!(outcome, Err(SubqError::Parse(msg)) if msg.contains(key)));
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn adjudication_bounds_each_batch_and_checks_overflow() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let reply = |start: usize, end: usize| -> eyre::Result<Reply> {
                let mut answers = VObject::new();
                for i in start..end {
                    answers.insert(format!("rel_{i}"), value!({"noul":0.4}));
                    answers.insert(format!("sup_{i}"), value!({"noul":0.9}));
                }
                answers.insert("sufficient_evidence", value!({"noul":0.2}));
                Ok(Reply::json(
                    200,
                    facet_json::to_string(&value!({"answers": (answers)}))?,
                ))
            };
            let server = MockServer::start(vec![reply(0, 127)?, reply(127, 128)?]).await?;
            let client = SnapClient::new(Client::new(), &server.base_url, logged_in(&c).await?)?;
            let outcome = Adjudicator::default()
                .adjudicate_findings(
                    "task",
                    vec![VerifiedFinding::default(); 128],
                    "surgical_brief",
                    false,
                    Some(&client),
                    None,
                    &c,
                )
                .await?;
            assert_eq!(outcome.dropped.len(), 128);
            assert!(outcome.abstain);
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            for (request, count) in requests.iter().zip([255, 3]) {
                assert_eq!(
                    request.body.as_object().unwrap()["questions"]
                        .as_object()
                        .unwrap()
                        .len(),
                    count
                );
            }
            Ok(())
        })
        .await
}
