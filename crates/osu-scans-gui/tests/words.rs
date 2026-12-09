use std::fs;
use std::path::Path;

fn texts() -> Vec<(String, String)> {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut found = Vec::new();
    for entry in fs::read_dir(ui).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        for line in fs::read_to_string(&path).unwrap().lines() {
            let mut parts = line.split('"');
            while let (Some(_), Some(text)) = (parts.next(), parts.next()) {
                found.push((name.clone(), text.to_owned()));
            }
        }
    }
    found
}

#[test]
fn the_window_uses_one_word_for_one_thing_and_says_nothing_twice() {
    let texts = texts();
    assert!(texts.len() > 300);
    for (file, text) in &texts {
        for wrong in [
            "Lazer",
            "osu! stable",
            "Lost Scores",
            "Scans made before",
            "go up by themselves",
            "next to the pictures",
        ] {
            assert!(!text.contains(wrong), "{file}: {text}");
        }
    }
    for right in [
        "A new scan builds them from your osu!stable and osu!lazer replays and profile.",
        "Scan again to add them.",
        "Copies the link to your pictures on the osu!Scans site",
        "How many plays the Lost scores and Potential Top pictures list",
    ] {
        assert!(texts.iter().any(|(_, text)| text == right), "{right}");
    }
}
