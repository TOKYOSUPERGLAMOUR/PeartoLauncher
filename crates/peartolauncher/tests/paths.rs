#[test]
fn archive_paths_cannot_escape_or_alias_the_destination() {
    use peartolauncher::safe_relative;
    assert!(safe_relative("models/clip/model.safetensors").is_some());
    for name in [
        "../x",
        "sub/../../x",
        "C:/x",
        "/x",
        "foo\\..\\x",
        "foo/NUL.txt",
        "foo/bar.",
    ] {
        assert!(safe_relative(name).is_none(), "{name}");
    }
}
