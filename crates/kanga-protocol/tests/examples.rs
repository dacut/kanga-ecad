//! The examples in `examples` are what is sent. Tests of the viewer read the same files.

use {
    kanga_protocol::{
        ClientMessage, ErrorInfo, Permission, Position, ProjectEntry, ProjectInfo, SceneUpdate,
        ServerMessage, SessionInfo, SheetInfo, UpdateHeader,
    },
    serde::{Serialize, de::DeserializeOwned},
    serde_json::Value,
    std::fmt::Debug,
};

/// Checks that a value is written as in the example, and that the example is read as the value.
fn check<T: Debug + DeserializeOwned + PartialEq + Serialize>(value: &T, example: &str) {
    let json: Value = serde_json::from_str(example).unwrap();
    assert_eq!(serde_json::to_value(value).unwrap(), json);
    assert_eq!(&serde_json::from_str::<T>(example).unwrap(), value);
}

fn position() -> Position {
    Position { instance: "0b2f6a52-52a1-4a0e-a2f4-3c4d1d4f6a10".to_owned(), revision: 7 }
}

fn project() -> ProjectInfo {
    let root = "demo/demo.kicad_sch";
    let sheet = |id: &str, name: &str, page: &str, file: &str| SheetInfo {
        id: id.to_owned(),
        name: name.to_owned(),
        page: page.to_owned(),
        file: file.to_owned(),
        parent: None,
        size: None,
    };
    let child = format!("{root}/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e");
    ProjectInfo {
        position: position(),
        name: "demo".to_owned(),
        error: None,
        problems: vec!["demo/none.kicad_sch (used by demo/demo.kicad_sch) does not exist".into()],
        sheets: vec![
            SheetInfo { size: Some([297.0, 210.0]), ..sheet(root, "demo", "1", root) },
            SheetInfo {
                parent: Some(root.to_owned()),
                ..sheet(&child, "Power", "2", "demo/none.kicad_sch")
            },
        ],
    }
}

#[test]
fn responses() {
    let session = SessionInfo { protocol_version: 1, permissions: vec![Permission::View] };
    check(&session, include_str!("examples/session.json"));
    let entry = ProjectEntry { path: "demo/demo.kicad_pro".to_owned(), name: "demo".to_owned() };
    check(&vec![entry], include_str!("examples/projects.json"));
    check(&project(), include_str!("examples/project.json"));
    let error = ErrorInfo { error: "there is no such project".to_owned() };
    check(&error, include_str!("examples/error.json"));
}

#[test]
fn messages() {
    let sheet = "demo/demo.kicad_sch".to_owned();
    let client = [
        ClientMessage::Watch { sheet: sheet.clone(), position: position() },
        ClientMessage::Unwatch { sheet: sheet.clone() },
    ];
    check(&client.to_vec(), include_str!("examples/client-messages.json"));

    let failed = ProjectInfo { error: Some("invalid project file".to_owned()), ..project() };
    let server = [
        ServerMessage::Project(failed),
        ServerMessage::Reload { sheet: sheet.clone() },
        ServerMessage::Gone { sheet },
    ];
    check(&server.to_vec(), include_str!("examples/server-messages.json"));
}

#[test]
fn updates() {
    let header = UpdateHeader { sheet: "é.kicad_sch".to_owned(), from: 7, revision: 9 };
    let update = SceneUpdate { header, change: b"KSCC" };
    let message = update.encode();
    assert_eq!(SceneUpdate::decode(&message).as_ref(), Ok(&update));
    let json = r#"{"sheet":"é.kicad_sch","from":7,"revision":9}"#;
    assert_eq!(message, [&[json.len() as u8, 0, 0, 0], json.as_bytes(), b"KSCC"].concat());

    // Without all of the header, there is no telling what it is for.
    for length in 0..message.len() - 4 {
        assert!(SceneUpdate::decode(&message[..length]).is_err(), "{length}");
    }
    assert!(SceneUpdate::decode(&[0xff; 8]).is_err());
}
