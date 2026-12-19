#![cfg(target_os = "macos")]

use lift::{archive::inspect, project::Project};
use plist::{Dictionary, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

fn strings(fields: &[(&str, &str)]) -> Dictionary {
    fields
        .iter()
        .map(|(k, v)| (k.to_string(), Value::String(v.to_string())))
        .collect()
}

// A Mach-O header and one LC_UUID command are enough for the real dwarfdump reader.
fn macho(uuid: u8) -> Vec<u8> {
    let mut data: Vec<u8> = [0xfeed_facfu32, 0x0100_000c, 0, 2, 1, 24, 0, 0, 0x1b, 24]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    data.extend([uuid; 16]);
    data
}

fn bundle(root: &Path, path: &Path, id: &str, uuid: u8) {
    fs::create_dir_all(path).unwrap();
    let exe = path.file_stem().unwrap().to_str().unwrap();
    let mut info = strings(&[
        ("CFBundleIdentifier", id),
        ("CFBundleShortVersionString", "1.0"),
        ("CFBundleVersion", "42"),
        ("CFBundleExecutable", exe),
    ]);
    info.insert(
        "CFBundleSupportedPlatforms".into(),
        Value::Array(vec![Value::String("iPhoneOS".into())]),
    );
    Value::Dictionary(info)
        .to_file_binary(path.join("Info.plist"))
        .unwrap();
    fs::write(path.join(exe), macho(uuid)).unwrap();
    let dsym = root.join("dSYMs").join(format!(
        "{}.dSYM/Contents/Resources/DWARF",
        path.file_name().unwrap().to_string_lossy()
    ));
    fs::create_dir_all(&dsym).unwrap();
    fs::write(dsym.join(exe), macho(uuid)).unwrap();
}

struct Fixture {
    dir: TempDir,
    app: PathBuf,
    project: Project,
}
impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let app = root.join("Products/Applications/Demo.app");
        let props = strings(&[
            ("ApplicationPath", "Applications/Demo.app"),
            ("CFBundleIdentifier", "com.example.demo"),
            ("CFBundleShortVersionString", "1.0"),
            ("CFBundleVersion", "42"),
            ("Team", "EXAMPLE"),
        ]);
        let archive: Dictionary = [("ApplicationProperties", Value::Dictionary(props))]
            .into_iter()
            .collect();
        Value::Dictionary(archive)
            .to_file_xml(root.join("Info.plist"))
            .unwrap();
        bundle(root, &app, "com.example.demo", 1);
        bundle(
            root,
            &app.join("PlugIns/Clock.appex"),
            "com.example.demo.clock",
            2,
        );
        bundle(
            root,
            &app.join("PlugIns/Status.appex"),
            "com.example.demo.status",
            3,
        );
        let project = toml::from_str(
            r#"
schema=1
name="Demo"
id="03b9c95d-82ec-4515-8bf5-410ddd8366ee"
[apple]
bundle="com.example.demo"
team="EXAMPLE"
[inspect]
extensions=["com.example.demo.clock","com.example.demo.status"]
"#,
        )
        .unwrap();
        Self { dir, app, project }
    }
    fn error(&self) -> String {
        inspect(self.dir.path(), Some(&self.project))
            .err()
            .unwrap()
            .to_string()
    }
}

#[test]
fn reads_every_extension_and_matches_per_architecture_uuids() {
    let f = Fixture::new();
    let result = inspect(f.dir.path(), Some(&f.project)).unwrap();
    assert_eq!(result.extensions.len(), 2);
    assert_eq!(result.app.symbol_uuids["arm64"].as_bytes(), &[1; 16]);
    assert_eq!(
        result.extensions[1].symbol_uuids["arm64"].as_bytes(),
        &[3; 16]
    );
}

#[test]
fn missing_declared_widget_fails_even_if_another_widget_is_present() {
    let f = Fixture::new();
    fs::remove_dir_all(f.app.join("PlugIns/Status.appex")).unwrap();
    assert!(f.error().contains("missing [\"com.example.demo.status\"]"));
}

#[test]
fn archive_and_payload_must_agree_on_the_version() {
    let f = Fixture::new();
    let path = f.app.join("Info.plist");
    let mut info = Value::from_file(&path).unwrap();
    info.as_dictionary_mut().unwrap().insert(
        "CFBundleShortVersionString".into(),
        Value::String("0.9".into()),
    );
    info.to_file_xml(path).unwrap();
    assert!(
        f.error()
            .contains("archive metadata expects com.example.demo 1.0")
    );
}

#[test]
fn same_name_wrong_dsym_fails() {
    let f = Fixture::new();
    fs::write(
        f.dir
            .path()
            .join("dSYMs/Status.appex.dSYM/Contents/Resources/DWARF/Status"),
        macho(4),
    )
    .unwrap();
    assert!(
        f.error()
            .contains("dSYM UUID mismatch for com.example.demo.status")
    );
}
