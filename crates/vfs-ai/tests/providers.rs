//! Wire shapes and parsing of both providers against the local mock (VFS-28 R4, R6.1, R7, R9).

mod common;

use common::*;
use vfs_ai::mock::{MockResponse, MockServer};
use vfs_ai::{
    models_for, AnswerEvent, CancelToken, Provider, RawCitation, RewriteRequest, Turn, Usage,
    ANSWER_MAX_TOKENS, ANTHROPIC_VERSION, REWRITE_MAX_TOKENS,
};

fn rewrite_request() -> RewriteRequest {
    RewriteRequest {
        system_prompt: "Reescribe la pregunta.".into(),
        question: "¿cuánto pagué de fianza por el piso de la calle Mayor?".into(),
    }
}

/// VFS-28 R4: «Probar» calls the model list with the key, which costs no tokens.
#[test]
fn validate_key_lists_models_with_the_key() {
    for provider in [Provider::Anthropic, Provider::OpenAi] {
        let mock = MockServer::start(vec![ok_json(r#"{"data":[]}"#)]);
        model_at(provider, &mock).validate_key().unwrap();
        let req = &mock.requests()[0];
        assert_eq!(
            (req.method.as_str(), req.path.as_str()),
            ("GET", "/v1/models")
        );
        match provider {
            Provider::Anthropic => {
                assert_eq!(req.header("x-api-key"), Some(TEST_KEY));
                assert_eq!(req.header("anthropic-version"), Some(ANTHROPIC_VERSION));
            }
            Provider::OpenAi => {
                assert_eq!(
                    req.header("authorization"),
                    Some(&*format!("Bearer {TEST_KEY}"))
                );
            }
        }
    }
}

/// VFS-28 R6.1, R7: the Anthropic rewrite uses the cheap model, strict structured output,
/// thinking off and `max_tokens` 300; its JSON parses into the rewrite.
#[test]
fn anthropic_rewrite() {
    let mock = MockServer::start(vec![ok_json(ANTHROPIC_REWRITE)]);
    let (rewrite, raw, usage) = model_at(Provider::Anthropic, &mock)
        .rewrite(&rewrite_request(), &CancelToken::new())
        .unwrap();
    assert_eq!(rewrite.keywords, ["fianza", "piso", "Mayor"]);
    assert_eq!(rewrite.folder_hint.as_deref(), Some("Contratos"));
    assert_eq!(rewrite.date_from, None);
    assert!(raw.contains("\"phrases\""));
    assert_eq!(
        usage,
        Usage {
            input_tokens: 812,
            output_tokens: 61,
            ..Usage::default()
        }
    );
    let body = mock.requests()[0].json();
    assert_eq!(mock.requests()[0].path, "/v1/messages");
    assert_eq!(body["model"], models_for(Provider::Anthropic).rewrite);
    assert_eq!(body["max_tokens"], REWRITE_MAX_TOKENS);
    assert_eq!(body["thinking"]["type"], "disabled");
    assert_eq!(body["output_config"]["format"]["type"], "json_schema");
    assert_eq!(
        body["output_config"]["format"]["schema"]["additionalProperties"],
        false
    );
}

/// VFS-28 R6.1, R7: the OpenAI rewrite uses the cheap model, strict JSON schema and
/// `max_output_tokens` 300; cached tokens are split from the input. VFS-46 AC-3: reasoning is
/// `none`, since `gpt-6-luna` rejects `minimal` with a 400.
#[test]
fn openai_rewrite() {
    let mock = MockServer::start(vec![ok_json(OPENAI_REWRITE)]);
    let (rewrite, _, usage) = model_at(Provider::OpenAi, &mock)
        .rewrite(&rewrite_request(), &CancelToken::new())
        .unwrap();
    assert_eq!(rewrite.synonyms, ["depósito"]);
    assert_eq!(rewrite.date_from.as_deref(), Some("2021-01-01"));
    assert_eq!(usage.input_tokens, 800);
    assert_eq!(usage.cache_read_tokens, 100);
    assert_eq!(usage.output_tokens, 70);
    let body = mock.requests()[0].json();
    assert_eq!(mock.requests()[0].path, "/v1/responses");
    assert_eq!(body["model"], models_for(Provider::OpenAi).rewrite);
    assert_eq!(body["reasoning"]["effort"], "none");
    assert_eq!(body["max_output_tokens"], REWRITE_MAX_TOKENS);
    assert_eq!(body["text"]["format"]["strict"], true);
    assert_eq!(body["store"], false);
}

/// VFS-28 R7, R7a and VFS-46 AC-6: the Anthropic answer sends the numbered passages ahead of
/// the question, never in the system prompt, asks for the JSON answer schema with `max_tokens`
/// 1,200, and returns the text and every citation as given, including an index never sent (28c
/// drops it).
#[test]
fn anthropic_answer_streams_text_and_citations() {
    let mock = MockServer::start(vec![MockResponse::sse(ANTHROPIC_ANSWER)]);
    let request = answer_request();
    let mut streamed = String::new();
    let answer = model_at(Provider::Anthropic, &mock)
        .answer(&request, &CancelToken::new(), &mut |e| {
            let AnswerEvent::Text(t) = e;
            streamed.push_str(&t);
        })
        .unwrap();
    assert_eq!(streamed, answer.text());
    assert_eq!(
        answer.text(),
        "Según el contrato, la fianza fue de 1.200 €, pagada en 2021."
    );
    let cited: Vec<usize> = answer
        .blocks
        .iter()
        .flat_map(|b| b.citations.iter().map(|c| c.passage))
        .collect();
    assert_eq!(cited, [0, 2, 12]);
    assert_eq!(
        answer.blocks[0].citations[0].quote,
        "La fianza asciende a 1.200 euros."
    );
    assert_eq!(
        answer.usage,
        Usage {
            input_tokens: 9300,
            output_tokens: 587,
            ..Usage::default()
        }
    );
    assert_eq!(answer.model, models_for(Provider::Anthropic).answer);
    assert_eq!(answer.stop_reason.as_deref(), Some("end_turn"));

    let body = mock.requests()[0].json();
    assert_eq!(body["model"], models_for(Provider::Anthropic).answer);
    assert_eq!(body["max_tokens"], ANSWER_MAX_TOKENS);
    assert_eq!(body["stream"], true);
    assert_eq!(body["thinking"]["type"], "between_tools");
    let schema = &body["output_config"]["format"]["schema"];
    assert!(schema["required"]
        .as_array()
        .unwrap()
        .contains(&"found".into()));
    let system = body["system"].as_str().unwrap();
    assert!(
        !system.contains("La fianza asciende"),
        "passage text in the system prompt"
    );
    let content = body["messages"][0]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2);
    let passages = content[0]["text"].as_str().unwrap();
    assert!(passages.starts_with("[P0] Documento0.pdf · p. 1\nLa fianza asciende a 1.200 euros."));
    assert_eq!(content[1]["text"], "¿Cuánto pagué de fianza?");
}

/// VFS-28 D7: the cheap tier answers with the cheap model, thinking disabled.
#[test]
fn cheap_answers_use_the_cheap_model() {
    let mock = MockServer::start(vec![MockResponse::sse(ANTHROPIC_ANSWER)]);
    let mut request = answer_request();
    request.cheap = true;
    model_at(Provider::Anthropic, &mock)
        .answer(&request, &CancelToken::new(), &mut |_| {})
        .unwrap();
    let body = mock.requests()[0].json();
    assert_eq!(body["model"], models_for(Provider::Anthropic).cheap_answer);
    assert_eq!(body["thinking"]["type"], "disabled");
}

/// VFS-46 AC-4: a request naming a model answers with it. Opus 5.5 cannot turn thinking off,
/// so it is sent no `thinking` and `low` effort.
#[test]
fn a_named_model_answers_and_opus_thinks_at_low_effort() {
    let mock = MockServer::start(vec![MockResponse::sse(ANTHROPIC_ANSWER)]);
    let mut request = answer_request();
    request.model = Some(vfs_ai::cost::CLAUDE_OPUS);
    model_at(Provider::Anthropic, &mock)
        .answer(&request, &CancelToken::new(), &mut |_| {})
        .unwrap();
    let body = mock.requests()[0].json();
    assert_eq!(body["model"], "claude-opus-5-5");
    assert!(body.get("thinking").is_none());
    assert_eq!(body["output_config"]["effort"], "low");
}

/// VFS-28 R9: a follow-up sends the same passages, then the earlier question and answer, then
/// the new question.
#[test]
fn follow_up_carries_the_thread() {
    for provider in [Provider::Anthropic, Provider::OpenAi] {
        let reply = match provider {
            Provider::Anthropic => MockResponse::sse(ANTHROPIC_ANSWER),
            Provider::OpenAi => MockResponse::sse(OPENAI_ANSWER),
        };
        let mock = MockServer::start(vec![reply]);
        let mut request = answer_request();
        request.earlier = vec![Turn {
            question: "¿Cuánto pagué de fianza?".into(),
            answer: "1.200 €.".into(),
        }];
        request.question = "¿Y en qué año?".into();
        model_at(provider, &mock)
            .answer(&request, &vfs_ai::CancelToken::new(), &mut |_| {})
            .unwrap();
        let body = mock.requests()[0].json();
        let turns = match provider {
            Provider::Anthropic => body["messages"].as_array().unwrap().clone(),
            Provider::OpenAi => body["input"].as_array().unwrap().clone(),
        };
        assert_eq!(turns.len(), 3, "{provider}");
        let first = turns[0]["content"].to_string();
        assert!(
            first.contains("La fianza asciende a 1.200 euros."),
            "{provider}"
        );
        assert!(first.contains("¿Cuánto pagué de fianza?"), "{provider}");
        assert_eq!(turns[1]["role"], "assistant");
        assert_eq!(turns[1]["content"], "1.200 €.");
        assert_eq!(turns[2]["content"], "¿Y en qué año?");
    }
}

/// VFS-46 AC-2, VFS-57 AC-2 (R1): OpenAI's answer schema asks for a `found` verdict, and the
/// answer carries it with its citations, kept whatever the verdict: the check decides not
/// found or partial.
#[test]
fn openai_found_false_is_carried_with_its_citations() {
    let sse = OPENAI_ANSWER.replace("\\\"found\\\":true", "\\\"found\\\":false");
    assert_ne!(sse, OPENAI_ANSWER, "the fixture carries found");
    let mock = MockServer::start(vec![MockResponse::sse(&sse)]);
    let answer = model_at(Provider::OpenAi, &mock)
        .answer(&answer_request(), &CancelToken::new(), &mut |_| {})
        .unwrap();
    assert!(!answer.found);
    assert!(answer.blocks.iter().any(|b| !b.citations.is_empty()));
    let body = mock.requests()[0].json();
    let schema = &body["text"]["format"]["schema"];
    assert!(schema["required"]
        .as_array()
        .unwrap()
        .contains(&"found".into()));
}

/// VFS-60 AC-3 (R4): a request that asks for a title gets it in the answer's own response; one
/// that does not sends the schema without it.
#[test]
fn an_answer_names_the_conversation_when_asked() {
    let sse = OPENAI_ANSWER.replace(
        "\\\"found\\\":true",
        "\\\"found\\\":true,\\\"title\\\":\\\"Fianza del piso\\\"",
    );
    assert_ne!(sse, OPENAI_ANSWER, "the fixture carries found");
    let mock = MockServer::start(vec![
        MockResponse::sse(&sse),
        MockResponse::sse(OPENAI_ANSWER),
    ]);
    let model = model_at(Provider::OpenAi, &mock);
    let mut request = answer_request();
    request.title = true;
    let ask = |r| model.answer(r, &CancelToken::new(), &mut |_| {}).unwrap();
    assert_eq!(ask(&request).title.as_deref(), Some("Fianza del piso"));
    assert_eq!(ask(&answer_request()).title, None);
    let asked = |i: usize| {
        let body = mock.requests()[i].json();
        let schema = body["text"]["format"]["schema"].clone();
        let required = schema["required"].as_array().unwrap().clone();
        (
            required.contains(&"title".into()),
            schema["properties"]["title"].is_object(),
        )
    };
    assert_eq!((asked(0), asked(1)), ((true, true), (false, false)));
}

/// VFS-28 R7: the OpenAI answer numbers the passages in the input, asks for strict JSON and
/// returns its citations as given (28c drops the one whose quote is not in its passage).
/// VFS-46 AC-3: the answer request also sends reasoning `none`.
#[test]
fn openai_answer_parses_json_citations() {
    let mock = MockServer::start(vec![MockResponse::sse(OPENAI_ANSWER)]);
    let mut events = Vec::new();
    let answer = model_at(Provider::OpenAi, &mock)
        .answer(&answer_request(), &CancelToken::new(), &mut |e| {
            events.push(e)
        })
        .unwrap();
    assert_eq!(answer.text(), "La fianza fue de 1.200 € [P0].");
    assert_eq!(
        events,
        [AnswerEvent::Text("La fianza fue de 1.200 € [P0].".into())]
    );
    assert_eq!(
        answer.blocks[0].citations,
        [
            RawCitation {
                passage: 0,
                quote: "La fianza asciende a 1.200 euros.".into()
            },
            RawCitation {
                passage: 1,
                quote: "no está en el pasaje".into()
            },
        ]
    );
    assert_eq!(answer.usage.input_tokens, 9500);
    assert_eq!(answer.usage.output_tokens, 120);
    let body = mock.requests()[0].json();
    assert_eq!(body["model"], models_for(Provider::OpenAi).answer);
    assert_eq!(body["reasoning"]["effort"], "none");
    assert_eq!(body["max_output_tokens"], ANSWER_MAX_TOKENS);
    assert_eq!(body["text"]["format"]["strict"], true);
    assert!(!body["instructions"]
        .as_str()
        .unwrap()
        .contains("La fianza asciende"));
    let data = body["input"][0]["content"][0]["text"].as_str().unwrap();
    assert!(data.starts_with("[P0] Documento0.pdf · p. 1\nLa fianza asciende a 1.200 euros."));
    assert!(data.contains("[P9] "));
}

/// VFS-28 R10, R13: cancelling mid-stream stops the answer and returns the usage reported so
/// far, which prices output at `max_tokens` when none arrived.
#[test]
fn cancelled_stream_reports_partial_usage() {
    let mock = MockServer::start(vec![MockResponse::sse(ANTHROPIC_ANSWER)]);
    let cancel = CancelToken::new();
    let err = model_at(Provider::Anthropic, &mock)
        .answer(&answer_request(), &cancel, &mut |_| cancel.cancel())
        .unwrap_err();
    let vfs_ai::AiError::Cancelled { usage } = err else {
        panic!("{err:?}")
    };
    assert_eq!(usage.map(|u| u.input_tokens), Some(9300));
    let priced = Usage::for_cancelled(
        usage.map(|u| Usage {
            output_tokens: 0,
            ..u
        }),
        ANSWER_MAX_TOKENS,
    );
    assert_eq!(priced.output_tokens, u64::from(ANSWER_MAX_TOKENS));
}
