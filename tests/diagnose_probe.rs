#[test]
fn ocr_languages_probe() {
    println!("languages: {:?}", screenword::ocr::available_languages());
    println!("english: {}", screenword::ocr::english_supported());
}

#[test]
fn window_lookup_probe() {
    println!(
        "running: {:?}",
        screenword::capture_window::find_window_by_class("ScreenWordMain").is_some()
    );
}
