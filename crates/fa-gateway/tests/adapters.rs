//! Each adapter against a fake server replaying recorded answers.

mod support;

use fa_gateway::{
    Anthropic, ChatRequest, ChoiceRequest, Gemini, Jev, OpenAiCompatible, Provider, ProviderError,
    Secret,
};
use support::{client, fixture, serve};

fn chat(web_search: bool) -> ChatRequest {
    ChatRequest {
        system: Some("Be brief.".into()),
        user: "Gift ideas for a map lover".into(),
        max_tokens: 200,
        web_search,
    }
}

fn choice() -> ChoiceRequest {
    ChoiceRequest {
        question: "How urgent is this?".into(),
        options: vec!["urgent".into(), "later".into()],
        state: r#"{"days_left":2}"#.into(),
    }
}

#[tokio::test]
async fn openai_compatible_local_without_a_key() {
    let fake = serve(vec![(200, fixture("openai_chat.json"))]).await;
    let local = OpenAiCompatible::new(
        client(),
        "local",
        format!("{}/v1/", fake.url),
        None,
        "llama3.2",
    );
    let answer = local.chat(&chat(false)).await.unwrap();
    assert_eq!(answer.text, "Try a framed map of the town.");
    assert_eq!(answer.usage.input_tokens, 21);
    assert_eq!(answer.usage.output_tokens, 9);
    assert!(answer.sources.is_empty());

    let seen = &fake.requests()[0];
    assert_eq!(seen.path, "/v1/chat/completions");
    assert!(!seen.headers.contains_key("authorization"));
    assert_eq!(seen.body["model"], "llama3.2");
    assert_eq!(seen.body["max_tokens"], 200);
    assert_eq!(seen.body["messages"][0]["role"], "system");
    assert_eq!(
        seen.body["messages"][1]["content"],
        "Gift ideas for a map lover"
    );
}

#[tokio::test]
async fn openai_compatible_hosted_sends_the_key_and_refuses_search() {
    let fake = serve(vec![
        (200, fixture("openai_chat.json")),
        (401, r#"{"error":{"message":"bad key: sk-secret"}}"#.into()),
        (500, "{}".into()),
    ])
    .await;
    let hosted = OpenAiCompatible::new(
        client(),
        "openai",
        format!("{}/v1", fake.url),
        Some(Secret::new("sk-test")),
        "gpt-x",
    );
    hosted.chat(&chat(false)).await.unwrap();
    assert_eq!(
        fake.requests()[0].headers["authorization"],
        "Bearer sk-test"
    );
    assert_eq!(
        hosted.chat(&chat(true)).await.unwrap_err(),
        ProviderError::Unsupported
    );
    assert_eq!(
        hosted.chat(&chat(false)).await.unwrap_err(),
        ProviderError::Unauthorized
    );
    let e = hosted.chat(&chat(false)).await.unwrap_err();
    assert_eq!(e, ProviderError::Status(500));
    // Neither the key nor the body is in an error's text.
    assert!(!e.to_string().contains("sk-"));
    // It does not do choose.
    assert_eq!(
        hosted.choose(&choice()).await.unwrap_err(),
        ProviderError::Unsupported
    );
    assert_eq!(format!("{:?}", Secret::new("sk-test")), "Secret(..)");
}

#[tokio::test]
async fn anthropic_text_without_search_sends_no_tool() {
    let fake = serve(vec![(200, fixture("anthropic_text.json"))]).await;
    let a = Anthropic::new(
        client(),
        &fake.url,
        Secret::new("ak-test"),
        "claude-haiku-5-5",
    );
    let answer = a.chat(&chat(false)).await.unwrap();
    assert_eq!(answer.text, "Here is a short answer.");
    assert_eq!(answer.usage.input_tokens, 30);
    assert_eq!(answer.usage.web_searches, 0);

    let seen = &fake.requests()[0];
    assert_eq!(seen.path, "/v1/messages");
    assert_eq!(seen.headers["x-api-key"], "ak-test");
    assert_eq!(seen.headers["anthropic-version"], "2023-06-01");
    assert_eq!(seen.body["model"], "claude-haiku-5-5");
    assert_eq!(seen.body["system"], "Be brief.");
    assert_eq!(seen.body["max_tokens"], 200);
    assert!(seen.body.get("tools").is_none());
}

#[tokio::test]
async fn anthropic_web_search_collects_sources_once_per_url() {
    let fake = serve(vec![(200, fixture("anthropic_search.json"))]).await;
    let a = Anthropic::new(client(), &fake.url, Secret::new("k"), "claude-haiku-5-5");
    let answer = a.chat(&chat(true)).await.unwrap();
    assert_eq!(answer.text, "Let me search.Keep it under 40C.");
    assert_eq!(answer.usage.web_searches, 1);
    assert_eq!(answer.usage.input_tokens, 1200);
    assert_eq!(answer.usage.output_tokens, 85);
    let urls: Vec<_> = answer.sources.iter().map(|s| s.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://example.org/a",
            "https://example.org/b",
            "https://example.org/c"
        ]
    );
    assert_eq!(answer.sources[0].title, "Page A");

    let tool = &fake.requests()[0].body["tools"][0];
    assert_eq!(tool["type"], "web_search_20250305");
    assert_eq!(tool["name"], "web_search");
    assert_eq!(tool["max_uses"], 5);
}

#[tokio::test]
async fn anthropic_continues_a_paused_turn_and_skips_search_errors() {
    let fake = serve(vec![
        (200, fixture("anthropic_pause.json")),
        (200, fixture("anthropic_continued.json")),
    ])
    .await;
    let a = Anthropic::new(client(), &fake.url, Secret::new("k"), "claude-haiku-5-5");
    let answer = a.chat(&chat(true)).await.unwrap();
    assert_eq!(answer.text, "No search results.");
    assert!(answer.sources.is_empty());
    assert_eq!(answer.usage.input_tokens, 250);
    assert_eq!(answer.usage.output_tokens, 22);

    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    let messages = requests[1].body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["role"], "assistant");
}

#[tokio::test]
async fn anthropic_errors_map_to_typed_errors() {
    let fake = serve(vec![
        (429, "{}".into()),
        (529, "{}".into()),
        (200, "not json".into()),
        (200, r#"{"content":[]}"#.into()),
    ])
    .await;
    let a = Anthropic::new(client(), &fake.url, Secret::new("k"), "m");
    assert_eq!(
        a.chat(&chat(false)).await.unwrap_err(),
        ProviderError::RateLimited
    );
    assert_eq!(
        a.chat(&chat(false)).await.unwrap_err(),
        ProviderError::Overloaded
    );
    assert!(matches!(
        a.chat(&chat(false)).await.unwrap_err(),
        ProviderError::BadResponse(_)
    ));
    assert!(matches!(
        a.chat(&chat(false)).await.unwrap_err(),
        ProviderError::BadResponse(_)
    ));
    assert_eq!(
        a.choose(&choice()).await.unwrap_err(),
        ProviderError::Unsupported
    );
}

#[tokio::test]
async fn gemini_generate_content() {
    let fake = serve(vec![(200, fixture("gemini_generate.json"))]).await;
    let g = Gemini::new(client(), &fake.url, Secret::new("gk"), "gemini-x");
    let answer = g.chat(&chat(false)).await.unwrap();
    assert_eq!(answer.text, "Plan the party early.");
    assert_eq!(answer.usage.input_tokens, 14);
    assert_eq!(answer.usage.output_tokens, 5);

    let seen = &fake.requests()[0];
    assert_eq!(seen.path, "/v1beta/models/gemini-x:generateContent");
    assert_eq!(seen.headers["x-goog-api-key"], "gk");
    assert_eq!(seen.body["generationConfig"]["maxOutputTokens"], 200);
    assert_eq!(
        seen.body["systemInstruction"]["parts"][0]["text"],
        "Be brief."
    );
    assert_eq!(
        seen.body["contents"][0]["parts"][0]["text"],
        "Gift ideas for a map lover"
    );
    assert_eq!(
        g.chat(&chat(true)).await.unwrap_err(),
        ProviderError::Unsupported
    );
}

#[tokio::test]
async fn jev_choice_question() {
    let fake = serve(vec![
        (200, fixture("jev_choice.json")),
        (200, fixture("jev_bad_choice.json")),
        (422, "{}".into()),
    ])
    .await;
    let jev = Jev::new(client(), &fake.url, Secret::new("jk"), "jev-latest");
    let answer = jev.choose(&choice()).await.unwrap();
    assert_eq!(answer.choice, "urgent");
    assert_eq!(answer.usage.input_tokens, 357);
    assert_eq!(answer.usage.output_tokens, 38);

    let seen = &fake.requests()[0];
    assert_eq!(seen.path, "/v1/systemone");
    assert_eq!(seen.headers["authorization"], "Bearer jk");
    assert_eq!(seen.body["model"], "jev-latest");
    assert_eq!(seen.body["state"], r#"{"days_left":2}"#);
    let q = &seen.body["questions"]["q"];
    assert_eq!(q["type"], "choice");
    assert_eq!(q["instructions"], "How urgent is this?");
    assert!(q["criteria"]["urgent"].is_null());
    assert!(q["criteria"].as_object().unwrap().contains_key("later"));

    // A choice that is not an option is refused.
    assert!(matches!(
        jev.choose(&choice()).await.unwrap_err(),
        ProviderError::BadResponse(_)
    ));
    assert_eq!(
        jev.choose(&choice()).await.unwrap_err(),
        ProviderError::Status(422)
    );
    // No free text, and no choice without options.
    assert_eq!(
        jev.chat(&chat(false)).await.unwrap_err(),
        ProviderError::Unsupported
    );
    let none = ChoiceRequest {
        options: vec![],
        ..choice()
    };
    assert_eq!(
        jev.choose(&none).await.unwrap_err(),
        ProviderError::Unsupported
    );
}

#[tokio::test]
async fn list_models_names_the_models_each_service_offers() {
    let fake = serve(vec![(
        200,
        r#"{"object":"list","data":[{"id":"llama3.2"},{"id":"qwen3:8b"}]}"#.into(),
    )])
    .await;
    let local = OpenAiCompatible::new(client(), "local", format!("{}/v1", fake.url), None, "x");
    assert_eq!(local.list_models().await.unwrap(), ["llama3.2", "qwen3:8b"]);
    assert_eq!(fake.requests()[0].path, "/v1/models");
    assert!(!fake.requests()[0].headers.contains_key("authorization"));

    let fake = serve(vec![
        (
            200,
            r#"{"data":[{"id":"claude-haiku-5-5","type":"model"}],"has_more":false}"#.into(),
        ),
        (401, r#"{"error":{"message":"bad key"}}"#.into()),
    ])
    .await;
    let anthropic = Anthropic::new(client(), fake.url.clone(), Secret::new("sk-ant-test"), "m");
    assert_eq!(anthropic.list_models().await.unwrap(), ["claude-haiku-5-5"]);
    let seen = &fake.requests()[0];
    assert_eq!(seen.path, "/v1/models");
    assert_eq!(seen.headers["x-api-key"], "sk-ant-test");
    assert_eq!(seen.headers["anthropic-version"], "2023-06-01");
    assert_eq!(
        anthropic.list_models().await.unwrap_err(),
        ProviderError::Unauthorized
    );

    let fake = serve(vec![(
        200,
        r#"{"models":[{"name":"models/gemini-x"},{"name":"models/gemini-y"}]}"#.into(),
    )])
    .await;
    let gemini = Gemini::new(client(), fake.url.clone(), Secret::new("g-key"), "gemini-x");
    assert_eq!(
        gemini.list_models().await.unwrap(),
        ["gemini-x", "gemini-y"]
    );
    assert_eq!(fake.requests()[0].path, "/v1beta/models");
    assert_eq!(fake.requests()[0].headers["x-goog-api-key"], "g-key");

    // Jev has no call that costs nothing: nothing is sent.
    let fake = serve(vec![(200, "{}".into())]).await;
    let jev = Jev::new(client(), fake.url.clone(), Secret::new("k"), "jev-latest");
    assert_eq!(
        jev.list_models().await.unwrap_err(),
        ProviderError::Unsupported
    );
    assert!(fake.requests().is_empty());
}
