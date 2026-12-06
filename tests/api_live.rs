use screenword::api::{chat, Input};
use screenword::config::Config;

#[test]
fn live_text_lookup() {
    let Ok(key) = std::env::var("SCREENWORD_TEST_KEY") else {
        eprintln!("SCREENWORD_TEST_KEY not set; skipping live endpoint test");
        return;
    };
    let cfg = Config {
        api_key: key,
        timeout_secs: 120,
        ..Config::default()
    };
    let answer = chat(
        &cfg,
        &Input::Text("All packed and ready to rock. Let's move!".into()),
    )
    .expect("live endpoint");
    println!("answer: {answer}");
    assert!(!answer.is_empty());
}

#[test]
fn live_image_lookup() {
    let Ok(key) = std::env::var("SCREENWORD_TEST_KEY") else {
        eprintln!("SCREENWORD_TEST_KEY not set; skipping live endpoint test");
        return;
    };
    let cfg = Config {
        api_key: key,
        capture_mode: "image".into(),
        timeout_secs: 120,
        ..Config::default()
    };
    let png = std::fs::read("testdata/golden-savanna.png").expect("fixture");
    let answer = chat(&cfg, &Input::Png(png)).expect("live vision endpoint");
    println!("vision answer: {answer}");
    assert!(!answer.is_empty());
}
