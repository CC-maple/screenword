use screenword::capture::load_png;
use screenword::ocr::recognize;
use std::path::Path;

#[test]
fn recognizes_golden_savanna_dialogue() {
    let path = Path::new("testdata/golden-savanna.png");
    assert!(path.exists(), "missing fixture {}", path.display());
    let crop = load_png(path).expect("load fixture");
    let text = recognize(&crop).expect("Windows OCR");
    println!("OCR: {text}");
    assert!(
        text.to_ascii_lowercase().contains("packed")
            && text.to_ascii_lowercase().contains("move"),
        "unexpected OCR output: {text}"
    );
}

#[test]
fn saves_lookup_from_a_compatible_endpoint() {
    use screenword::{api, config::Config, db::Store};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    let image = load_png(Path::new("testdata/golden-savanna.png")).unwrap();
    let source = recognize(&image).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let expected = source.clone();
    let translation = "都收拾好了，出发吧！";
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("POST /v1/chat/completions "));
        let mut length = 0;
        while !line.trim().is_empty() {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("Content-Length") {
                    length = value.trim().parse().unwrap();
                }
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["messages"][1]["content"], expected);
        let response = serde_json::json!({"choices": [{"message": {"content": translation}}]}).to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        )
        .unwrap();
    });
    let config = Config {
        base_url: format!("http://{address}/v1"),
        api_key: "local-fixture".into(),
        timeout_secs: 5,
        ..Config::default()
    };
    let answer = api::chat(&config, &api::Input::Text(source.clone())).unwrap();
    server.join().unwrap();
    let path = std::env::temp_dir().join(format!("screenword-fixture-{}.db", std::process::id()));
    Store::open(&path).unwrap().add(&source, &answer).unwrap();
    let entries = Store::open(&path).unwrap().list("", 1).unwrap();
    assert_eq!(entries[0].source, source);
    assert_eq!(entries[0].translation, translation);
    std::fs::remove_file(path).unwrap();
}
