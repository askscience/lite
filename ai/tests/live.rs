//! The OpenAI-compatible path against a real service, by hand only:
//! `LITE_TEST_AI_BASE_URL`, `LITE_TEST_AI_KEY` and `LITE_TEST_AI_MODEL` in the
//! environment, then `cargo test -p lite-ai --features net --test live -- --ignored`.
//! Two short GETs of the model list; nothing is generated. The key is never
//! printed.

#![cfg(feature = "net")]

use std::time::Duration;

#[test]
#[ignore]
fn lists_the_models_of_a_real_endpoint() {
    let (Ok(base), Ok(key), Ok(model)) = (std::env::var("LITE_TEST_AI_BASE_URL"), std::env::var("LITE_TEST_AI_KEY"), std::env::var("LITE_TEST_AI_MODEL")) else {
        eprintln!("LITE_TEST_AI_* not set: skipped");
        return;
    };
    lite_ai::http::enable_https();
    let models = lite_ai::models::openai_models(&base, &key, Duration::from_secs(15)).expect("model list");
    assert!(models.iter().any(|m| m == &model), "{model} not in {models:?}");
    // A wrong key is refused, and the error does not carry the key.
    let err = lite_ai::models::openai_models(&base, "sk-wrong", Duration::from_secs(15)).unwrap_err();
    assert!(!err.contains(&key) && !err.contains("sk-wrong"), "{err}");
    println!("{} models, {model} among them", models.len());
}
