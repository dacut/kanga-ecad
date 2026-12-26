//! Tests of the server with designs in memory.

use {
    axum::{
        Router,
        body::{Body, to_bytes},
        http::{Request, Response, StatusCode},
    },
    futures_util::{SinkExt as _, StreamExt as _},
    kanga_kicad_project::{DesignLimits, FileError, FileErrorKind},
    kanga_protocol::{
        ClientMessage, ErrorInfo, INSTANCE_HEADER, Permission, Position, ProjectEntry, ProjectInfo,
        REVISION_HEADER, SceneUpdate, ServerMessage, SessionInfo,
    },
    kanga_scene::{Scene, SceneChange},
    kanga_server::{ServerOptions, router, serve},
    kanga_storage::{BoxFuture, MemoryStorage, Storage, StoredFile, Version},
    serde::de::DeserializeOwned,
    std::{
        fs,
        path::Path,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    },
    tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::{TcpListener, TcpStream},
        time::{Instant, sleep, timeout},
    },
    tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream, connect_async,
        tungstenite::{Message, client::IntoClientRequest as _},
    },
    tower::ServiceExt as _,
};

const PROJECT: &str = "demo/demo.kicad_pro";
const ROOT: &str = "demo/demo.kicad_sch";

/// How many wires there are. A viewer has to load a sheet with few again after a change or two, as
/// that is less than the changes.
const WIRES: usize = 90;

/// Longer than anything here takes.
const LONG: Duration = Duration::from_secs(20);

/// A schematic with wires that end at these places.
fn schematic(ends: &[u32]) -> String {
    let wires = ends.iter().enumerate().map(|(index, end)| {
        format!(
            r#"(wire (pts (xy 0 {index}) (xy {end} {index})) (stroke (width 0) (type default))
                (uuid "00000000-0000-0000-0000-0000000001{index:02}"))"#
        )
    });
    let wires: String = wires.collect();
    format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols) {wires}
            (sheet_instances (path "/" (page "1"))))"#
    )
}

fn storage() -> Arc<MemoryStorage> {
    let schematic = schematic(&[10; WIRES]);
    let files = [(PROJECT, "{}"), (ROOT, schematic.as_str()), ("bad/bad.kicad_pro", "{")];
    let storage: MemoryStorage = files.into_iter().collect();
    storage.insert("binary/binary.kicad_pro", vec![0xff]);
    Arc::new(storage)
}

/// Options for a server that is quick to notice things.
fn options() -> ServerOptions {
    ServerOptions { poll_interval: Duration::from_millis(5), ..ServerOptions::default() }
}

async fn request(server: &Router, path: &str, host: &str) -> Response<Body> {
    let request = Request::get(path).header("host", host).body(Body::empty()).unwrap();
    server.clone().oneshot(request).await.unwrap()
}

async fn body(response: Response<Body>) -> Vec<u8> {
    to_bytes(response.into_body(), usize::MAX).await.unwrap().to_vec()
}

async fn get<T: DeserializeOwned>(server: &Router, path: &str) -> T {
    let response = request(server, path, "localhost").await;
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    serde_json::from_slice(&body(response).await).unwrap()
}

/// The status and message of a request that fails.
async fn get_error(server: &Router, path: &str) -> (u16, String) {
    let response = request(server, path, "localhost").await;
    let status = response.status().as_u16();
    let error: ErrorInfo = serde_json::from_slice(&body(response).await).unwrap();
    (status, error.error)
}

async fn get_scene(server: &Router) -> (Scene, Position) {
    let path = format!("/api/scene?project={PROJECT}&sheet={ROOT}");
    let response = request(server, &path, "localhost").await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    let header = |name| headers[name].to_str().unwrap().to_owned();
    let position = Position {
        instance: header(INSTANCE_HEADER),
        revision: header(REVISION_HEADER).parse().unwrap(),
    };
    (Scene::decode(&body(response).await).unwrap(), position)
}

#[tokio::test]
async fn requests() {
    let server = router(storage(), options());
    let session: SessionInfo = get(&server, "/api/session").await;
    assert_eq!((session.protocol_version, session.permissions), (1, vec![Permission::View]));

    let projects: Vec<ProjectEntry> = get(&server, "/api/projects").await;
    let projects: Vec<_> = projects.iter().map(|p| (p.path.as_str(), p.name.as_str())).collect();
    let binary = ("binary/binary.kicad_pro", "binary");
    assert_eq!(projects, [("bad/bad.kicad_pro", "bad"), binary, (PROJECT, "demo")]);

    let project: ProjectInfo = get(&server, &format!("/api/project?project={PROJECT}")).await;
    assert_eq!((project.name.as_str(), project.position.revision), ("demo", 1));
    assert_eq!((project.sheets.len(), project.sheets[0].id.as_str()), (1, ROOT));
    assert_eq!(project.sheets[0].size, Some([297.0, 210.0]));

    let (scene, position) = get_scene(&server).await;
    assert_eq!((scene.items.len(), position), (WIRES, project.position));
}

/// What many get is not compressed for each of them.
#[tokio::test]
async fn nothing_is_compressed() {
    let server = router(storage(), options());
    let project = format!("project={PROJECT}");
    for path in
        ["projects", &format!("project?{project}"), &format!("scene?{project}&sheet={ROOT}")]
    {
        let request = Request::get(format!("/api/{path}"))
            .header("host", "localhost")
            .header("accept-encoding", "gzip");
        let response = server.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key("content-encoding"), "{path}");
    }
}

#[tokio::test]
async fn errors() {
    let server = router(storage(), options());
    for (path, status) in [
        ("/", 404),
        ("/api/none", 404),
        ("/api/project", 400),
        ("/api/project?project=../x.kicad_pro", 400),
        ("/api/project?project=demo/demo.kicad_sch", 404),
        ("/api/project?project=none.kicad_pro", 404),
        ("/api/project?project=bad/bad.kicad_pro", 422),
        ("/api/project?project=binary/binary.kicad_pro", 422),
        ("/api/scene?project=demo/demo.kicad_pro", 400),
        ("/api/scene?project=demo/demo.kicad_pro&sheet=none", 404),
    ] {
        let (actual, message) = get_error(&server, path).await;
        assert_eq!(actual, status, "{path}: {message}");
        assert!(!message.is_empty());
    }

    // Those that never get to what they are for say why in the same way.
    let live = format!("/api/live?project={PROJECT}");
    assert!(!get_error(&server, &live).await.1.is_empty());
    let post = Request::post("/api/session").header("host", "localhost").body(Body::empty());
    let response = server.clone().oneshot(post.unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    let error: ErrorInfo = serde_json::from_slice(&body(response).await).unwrap();
    assert!(!error.error.is_empty());

    // Other names could be those of a page that wants to read the projects.
    for (host, status) in [
        ("localhost:8017", 200),
        ("LOCALHOST", 200),
        ("127.0.0.1", 200),
        ("[::1]:80", 200),
        ("example.com", 421),
        ("localhost.example.com", 421),
        ("", 421),
    ] {
        assert_eq!(request(&server, "/api/session", host).await.status(), status, "{host}");
    }
}

/// The web viewer's files are served beside the data, and nothing outside of their directory is.
#[tokio::test]
async fn web_viewer() {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("web-viewer");
    let web = directory.join("dist");
    fs::create_dir_all(&web).unwrap();
    fs::write(web.join("index.html"), "<!doctype html>").unwrap();
    fs::write(web.join("app.js"), "1").unwrap();
    fs::write(directory.join("secret.txt"), "2").unwrap();

    let server = router(storage(), ServerOptions { web: Some(web), ..options() });
    for (path, kind, contents) in [
        ("/", "text/html", "<!doctype html>"),
        ("/?project=x", "text/html", "<!doctype html>"),
        ("/app.js", "text/javascript", "1"),
    ] {
        let response = request(&server, path, "localhost").await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let headers = response.headers();
        assert_eq!(headers["content-type"], kind);
        assert!(
            headers["content-security-policy"].to_str().unwrap().contains("default-src 'none'")
        );
        assert_eq!(body(response).await, contents.as_bytes());
    }
    for path in ["/none.js", "/../secret.txt", "/%2e%2e/secret.txt", "/api/none", "/api/x/y"] {
        assert_eq!(get_error(&server, path).await.0, 404, "{path}");
    }
    assert_eq!(request(&server, "/app.js", "example.com").await.status().as_u16(), 421);
    assert_eq!(get::<Vec<ProjectEntry>>(&server, "/api/projects").await.len(), 3);
}

/// A project that failed to open can be opened once it is repaired.
#[tokio::test]
async fn repaired_projects() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let path = "/api/project?project=bad/bad.kicad_pro";
    assert_eq!(get_error(&server, path).await.0, 422);
    storage.insert("bad/bad.kicad_pro", "{}");
    let project: ProjectInfo = get(&server, path).await;
    assert_eq!(project.problems.len(), 1, "{:?}", project.problems);
}

#[tokio::test]
async fn limits() {
    let path = format!("/api/project?project={PROJECT}");
    let limited = |change: fn(&mut ServerOptions)| {
        let mut options = options();
        change(&mut options);
        router(storage(), options)
    };
    let bytes = limited(|options| options.limits.project_bytes = 1_000);
    assert_eq!(get_error(&bytes, &path).await.0, 413);
    let files = limited(|options| options.limits.project_files = 1);
    assert_eq!(get_error(&files, &path).await.0, 413);
    let design = limited(|options| {
        options.limits.design = DesignLimits { bytes: 1_000, ..options.limits.design }
    });
    assert_eq!(get_error(&design, &path).await.0, 413);
    let memory = limited(|options| options.limits.design.memory = 10_000);
    assert_eq!(get_error(&memory, &path).await.0, 413);
    let drawing = limited(|options| options.limits.drawing_bytes = 1_000);
    let (status, message) = get_error(&drawing, &path).await;
    assert_eq!(status, 413);
    assert!(message.contains("1000 bytes of memory"), "{message}");

    // Even if the names are short enough as they are, they can be too long as JSON.
    let info = limited(|options| options.limits.info_bytes = 100);
    let (status, message) = get_error(&info, &path).await;
    assert_eq!(status, 413);
    assert!(message.contains("100 bytes"), "{message}");
    let info = limited(|options| options.limits.info_bytes = 1_000);
    assert_eq!(get::<ProjectInfo>(&info, &path).await.sheets.len(), 1);

    // Projects make room for others once nobody looks at them.
    let storage = storage();
    storage.insert("other.kicad_pro", "{}");
    let mut options = options();
    options.limits.open_projects = 1;
    options.idle_time = Duration::from_millis(50);
    let server = router(storage, options);
    let first: ProjectInfo = get(&server, &path).await;
    let other = "/api/project?project=other.kicad_pro";
    assert_eq!(get_error(&server, other).await.0, 503);
    let wait = async {
        while request(&server, other, "localhost").await.status() != StatusCode::OK {
            sleep(Duration::from_millis(5)).await;
        }
        while request(&server, &path, "localhost").await.status() != StatusCode::OK {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
    // Its revisions are not those from before.
    let again: ProjectInfo = get(&server, &path).await;
    assert_ne!(again.position.instance, first.position.instance);
}

/// Everybody who asks for a project at the same time gets the same one.
#[tokio::test(flavor = "multi_thread")]
async fn opened_once() {
    let server = router(storage(), options());
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let server = server.clone();
            tokio::spawn(async move { get_scene(&server).await.1 })
        })
        .collect();
    let mut positions = Vec::new();
    for task in tasks {
        positions.push(task.await.unwrap());
    }
    positions.dedup();
    assert_eq!(positions.len(), 1);
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Starts a server that can be connected to, and gives its address.
async fn listen(server: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    address
}

/// Connects as a page with this origin would.
async fn connect(address: &str, origin: Option<&str>) -> Result<Socket, u16> {
    let url = format!("ws://{address}/api/live?project={PROJECT}");
    let mut request = url.into_client_request().unwrap();
    if let Some(origin) = origin {
        request.headers_mut().insert("origin", origin.parse().unwrap());
    }
    match connect_async(request).await {
        Ok((socket, _)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => Err(response.status().into()),
        Err(error) => panic!("{error}"),
    }
}

/// The next message that is not a ping.
async fn receive(socket: &mut Socket) -> Message {
    let next = async {
        loop {
            match socket.next().await.unwrap().unwrap() {
                Message::Ping(_) | Message::Pong(_) => {}
                message => return message,
            }
        }
    };
    timeout(LONG, next).await.expect("a message in time")
}

async fn receive_message(socket: &mut Socket) -> ServerMessage {
    match receive(socket).await {
        Message::Text(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// Waits to be told that the project changed, and requests it.
async fn receive_project(server: &Router, socket: &mut Socket) -> ProjectInfo {
    let position = match receive_message(socket).await {
        ServerMessage::Project(position) => position,
        other => panic!("{other:?}"),
    };
    let project: ProjectInfo = get(server, &format!("/api/project?project={PROJECT}")).await;
    assert_eq!(project.position.instance, position.instance);
    assert!(project.position.revision >= position.revision);
    project
}

/// Applies the next update, and gives the revision it leads to.
async fn receive_update(socket: &mut Socket, scene: &mut Scene) -> u64 {
    let Message::Binary(message) = receive(socket).await else { panic!("not an update") };
    let update = SceneUpdate::decode(&message).unwrap();
    assert_eq!(update.header.sheet, ROOT);
    SceneChange::decode(update.change).unwrap().apply(scene).unwrap();
    update.header.revision
}

async fn send(socket: &mut Socket, message: &ClientMessage) {
    let text = serde_json::to_string(message).unwrap();
    socket.send(Message::Text(text.into())).await.unwrap();
}

async fn watch(socket: &mut Socket, position: &Position) {
    let position = position.clone();
    send(socket, &ClientMessage::Watch { sheet: ROOT.to_owned(), position }).await;
}

#[tokio::test]
async fn following_a_project() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let address = listen(server.clone()).await;
    let mut socket = connect(&address, Some(&format!("http://{address}"))).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    let (mut scene, position) = get_scene(&server).await;
    assert_eq!(position, project.position);
    watch(&mut socket, &position).await;

    let mut ends = [10; WIRES];
    for revision in 2..6 {
        ends[revision as usize] = 20;
        storage.insert(ROOT, schematic(&ends));
        assert_eq!(receive_update(&mut socket, &mut scene).await, revision);
        assert_eq!(scene, get_scene(&server).await.0);
    }

    // One who comes back gets all that changed in the meantime.
    let mut late = connect(&address, None).await.unwrap();
    receive_project(&server, &mut late).await;
    let mut old = {
        let first = router(self::storage(), options());
        get_scene(&first).await.0
    };
    watch(&mut late, &position).await;
    for revision in 2..6 {
        assert_eq!(receive_update(&mut late, &mut old).await, revision);
    }
    assert_eq!(old, scene);

    // A file that cannot be read says why, and leaves what there was.
    storage.insert(PROJECT, "{");
    let failed = receive_project(&server, &mut socket).await;
    assert!(failed.error.is_some());
    assert_eq!((failed.position.revision, failed.sheets), (6, project.sheets));
    storage.insert(PROJECT, "{}");
    let repaired = receive_project(&server, &mut socket).await;
    assert_eq!((repaired.position.revision, repaired.error), (7, None));

    // Neither does a schematic that no longer can be read.
    storage.insert(ROOT, "(");
    let failed = receive_project(&server, &mut socket).await;
    assert!(failed.error.unwrap().contains(ROOT));
    assert_eq!((failed.position.revision, failed.problems.len()), (8, 0));
    assert_eq!(get_scene(&server).await.0, scene);
    storage.insert(ROOT, schematic(&ends));
    let repaired = receive_project(&server, &mut socket).await;
    assert_eq!((repaired.position.revision, repaired.error), (9, None));

    // A change to all of the sheet.
    storage.insert(ROOT, schematic(&[33; WIRES]));
    let reload = ServerMessage::Reload { sheet: ROOT.to_owned() };
    assert_eq!(receive_message(&mut socket).await, reload);
    // The server waits for the viewer to have the new scene.
    let (mut scene, position) = get_scene(&server).await;
    watch(&mut socket, &position).await;
    let mut ends = [33; WIRES];
    ends[0] = 10;
    storage.insert(ROOT, schematic(&ends));
    receive_update(&mut socket, &mut scene).await;
    assert_eq!(scene, get_scene(&server).await.0);

    // The file is gone, but the project still has the sheet.
    storage.remove(ROOT);
    let without = receive_project(&server, &mut socket).await;
    assert_eq!(without.problems.len(), 1, "{:?}", without.problems);
}

/// Somebody who has the scene of a revision can follow it, even if the connection has not told of
/// that revision yet.
#[tokio::test(flavor = "multi_thread")]
async fn following_the_newest_revision() {
    let storage = storage();
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    receive_project(&server, &mut socket).await;
    let mut last = get_scene(&server).await.1;
    for end in 11..40 {
        storage.insert(ROOT, schematic(&[end; WIRES]));
        let next = async {
            loop {
                let position = get_scene(&server).await.1;
                if position != last {
                    return position;
                }
            }
        };
        last = timeout(LONG, next).await.unwrap();
        watch(&mut socket, &last).await;
        send(&mut socket, &ClientMessage::Unwatch { sheet: ROOT.to_owned() }).await;

        // The answer comes once the server is done with these. If the file changed before that, the
        // scene would rightly have to be loaded again. Nothing has to be here.
        socket.send(Message::Ping(Default::default())).await.unwrap();
        let answer = async {
            loop {
                match socket.next().await.unwrap().unwrap() {
                    Message::Ping(_) => {}
                    Message::Pong(_) => return,
                    other => panic!("{other:?}"),
                }
            }
        };
        timeout(LONG, answer).await.unwrap();
    }
    storage.insert(PROJECT, "{");
    assert!(receive_project(&server, &mut socket).await.error.is_some());
}

/// A storage that can be gone, with a file that cannot be read, one that takes long, and one that
/// somebody may be writing.
#[derive(Default)]
struct BadStorage {
    storage: Arc<MemoryStorage>,
    is_gone: AtomicBool,
    unreadable: &'static str,

    /// Reading this takes until it is no longer blocked.
    slow: &'static str,
    is_blocked: AtomicBool,

    /// This is different, and incomplete, each time somebody looks at it.
    written: Mutex<&'static str>,
    reads: AtomicUsize,
    searches: AtomicUsize,
}

impl BadStorage {
    fn check(&self) -> Result<(), FileError> {
        if self.is_gone.load(Ordering::Relaxed) {
            return Err(FileError::new("", FileErrorKind::Unavailable, "gone"));
        }
        Ok(())
    }
}

impl Storage for BadStorage {
    fn projects(&self) -> BoxFuture<'_, Result<Vec<String>, FileError>> {
        Box::pin(async move {
            self.searches.fetch_add(1, Ordering::Relaxed);
            sleep(Duration::from_millis(50)).await;
            self.storage.projects().await
        })
    }

    fn read<'a>(
        &'a self,
        path: &'a str,
        max_bytes: usize,
    ) -> BoxFuture<'a, Result<Option<StoredFile>, FileError>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.check()?;
            while path == self.slow && self.is_blocked.load(Ordering::Relaxed) {
                sleep(Duration::from_millis(1)).await;
            }
            if path == self.unreadable {
                return Err(FileError::new(path, FileErrorKind::PermissionDenied, "not yours"));
            }
            self.storage.read(path, max_bytes).await
        })
    }

    fn version<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<Option<Version>, FileError>> {
        Box::pin(async move {
            self.check()?;
            if path == *self.written.lock().unwrap() {
                self.storage.insert(path, "(");
            }
            self.storage.version(path).await
        })
    }
}

#[tokio::test]
async fn storage_that_is_gone_for_a_while() {
    let storage = Arc::new(BadStorage { storage: storage(), ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    let first = receive_project(&server, &mut socket).await;
    assert_eq!(first.error, None);

    storage.is_gone.store(true, Ordering::Relaxed);
    let gone = receive_project(&server, &mut socket).await;
    assert!(gone.error.is_some());
    assert_eq!(gone.sheets, first.sheets);
    // Nothing changed when it is back, but there is no longer an error.
    storage.is_gone.store(false, Ordering::Relaxed);
    let back = receive_project(&server, &mut socket).await;
    assert_eq!((back.error, back.position.revision), (None, 3));
}

/// Files that somebody starts to write while the project waits for its turn are left alone until
/// that is done.
#[tokio::test]
async fn files_that_change_while_waiting() {
    let storage = storage();
    storage.insert("slow.kicad_pro", "{}");
    let storage = Arc::new(BadStorage {
        storage,
        slow: "slow.kicad_pro",
        is_blocked: true.into(),
        ..BadStorage::default()
    });
    let mut options = options();
    options.limits.loading_projects = 1;
    let interval = options.poll_interval;
    let server = router(storage.clone(), options);
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    receive_project(&server, &mut socket).await;
    let (mut scene, position) = get_scene(&server).await;
    watch(&mut socket, &position).await;

    let slow = tokio::spawn({
        let server = server.clone();
        async move { get::<ProjectInfo>(&server, "/api/project?project=slow.kicad_pro").await }
    });
    sleep(interval * 5).await;
    let mut ends = [10; WIRES];
    ends[0] = 20;
    storage.storage.insert(ROOT, schematic(&ends));
    sleep(interval * 20).await;
    *storage.written.lock().unwrap() = ROOT;
    storage.is_blocked.store(false, Ordering::Relaxed);
    slow.await.unwrap();
    sleep(interval * 20).await;

    ends[0] = 30;
    *storage.written.lock().unwrap() = "";
    storage.storage.insert(ROOT, schematic(&ends));
    // There was no error, which would come first.
    assert_eq!(receive_update(&mut socket, &mut scene).await, 2);
    assert_eq!(scene, get_scene(&server).await.0);
}

/// A new file of the project is left alone as well until it is written.
#[tokio::test]
async fn new_files() {
    const CHILD: &str = "demo/child.kicad_sch";

    let storage = storage();
    storage.insert(CHILD, "(");
    let storage =
        Arc::new(BadStorage { storage, written: Mutex::new(CHILD), ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    assert_eq!(receive_project(&server, &mut socket).await.sheets.len(), 1);

    let reads = || storage.reads.load(Ordering::Relaxed);
    let before = reads();
    let sheet = r#"(sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-000000000002")
        (property "Sheetname" "Child") (property "Sheetfile" "child.kicad_sch"))"#;
    let pages = "(sheet_instances";
    let root = schematic(&[10; WIRES]).replace(pages, &format!("{sheet} {pages}"));
    storage.storage.insert(ROOT, root);
    let wait = async {
        while reads() < before + 3 {
            sleep(options().poll_interval).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
    sleep(options().poll_interval * 20).await;
    *storage.written.lock().unwrap() = "";
    let child = schematic(&[10]).replace("000000000001", "000000000003");
    storage.storage.insert(CHILD, child);

    // Nobody saw what was there before.
    let project = receive_project(&server, &mut socket).await;
    assert_eq!((project.sheets.len(), project.position.revision), (2, 2));
    assert!(project.error.is_none() && project.problems.is_empty(), "{project:?}");
}

/// Viewers are told if there is too much to say about a project after a change.
#[tokio::test]
async fn long_names() {
    let storage = storage();
    let mut options = options();
    options.limits.info_bytes = 2_000;
    let server = router(storage.clone(), options);
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    assert_eq!(receive_project(&server, &mut socket).await.sheets.len(), 1);

    let sheet = |name: &str| {
        let sheet = format!(
            r#"(sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-000000000002")
                (property "Sheetname" "{name}") (property "Sheetfile" "none.kicad_sch"))"#
        );
        let pages = "(sheet_instances";
        schematic(&[10; WIRES]).replace(pages, &format!("{sheet} {pages}"))
    };
    // As they are, and as JSON, in which each of these takes six bytes.
    for name in ["x".repeat(3_000), "\u{1}".repeat(1_000)] {
        storage.insert(ROOT, sheet(&name));
        let project = receive_project(&server, &mut socket).await;
        assert_eq!(project.sheets.len(), 1);
        assert!(project.error.unwrap().contains("2000 bytes"));
        storage.insert(ROOT, sheet("x"));
        let project = receive_project(&server, &mut socket).await;
        assert_eq!((project.sheets.len(), project.error), (2, None));
        storage.insert(ROOT, schematic(&[10; WIRES]));
        assert_eq!(receive_project(&server, &mut socket).await.sheets.len(), 1);
    }
}

/// Files that viewers still see are not forgotten if a change is refused, so that they are not
/// replaced by empty sheets if they come back broken.
#[tokio::test]
async fn refused_changes_forget_nothing() {
    let storage = storage();
    let sheet = |name: &str| {
        let sheet = format!(
            r#"(sheet (at 10 10) (size 20 20) (uuid "00000000-0000-0000-0000-000000000002")
                (property "Sheetname" "{name}") (property "Sheetfile" "{name}.kicad_sch"))"#
        );
        let pages = "(sheet_instances";
        schematic(&[10; WIRES]).replace(pages, &format!("{sheet} {pages}"))
    };
    storage.insert(ROOT, sheet("child"));
    storage.insert("demo/child.kicad_sch", schematic(&[20; WIRES]));
    let mut options = options();
    options.limits.info_bytes = 2_000;
    let server = router(storage.clone(), options);
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    assert_eq!((project.sheets.len(), project.problems.len()), (2, 0), "{project:?}");

    // This is refused, and does not use the child.
    storage.insert(ROOT, sheet(&"x".repeat(3_000)));
    let project = receive_project(&server, &mut socket).await;
    assert!(project.error.unwrap().contains("2000 bytes"));

    storage.insert("demo/child.kicad_sch", "(");
    storage.insert(ROOT, sheet("child"));
    let project = receive_project(&server, &mut socket).await;
    assert!(project.error.unwrap().contains("child.kicad_sch"));
    assert_eq!((project.sheets.len(), project.problems.len()), (2, 0));
}

/// A file that cannot be read is not tried again until it changes.
#[tokio::test]
async fn unreadable_file() {
    let storage =
        Arc::new(BadStorage { storage: storage(), unreadable: ROOT, ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let mut socket = connect(&listen(server.clone()).await, None).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    assert_eq!(project.problems.len(), 1, "{:?}", project.problems);

    let reads = || storage.reads.load(Ordering::Relaxed);
    let before = reads();
    sleep(options().poll_interval * 20).await;
    assert_eq!(reads(), before);
    storage.storage.insert(ROOT, "");
    let wait = async {
        while reads() == before {
            sleep(options().poll_interval).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
}

/// Many who ask for the projects at the same time are answered together.
#[tokio::test]
async fn projects_are_looked_for_once() {
    let storage = Arc::new(BadStorage { storage: storage(), ..BadStorage::default() });
    let server = router(storage.clone(), options());
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let server = server.clone();
            tokio::spawn(async move { get::<Vec<ProjectEntry>>(&server, "/api/projects").await })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.unwrap().len(), 3);
    }
    // The first may have started before the others asked.
    assert!(storage.searches.load(Ordering::Relaxed) <= 2);

    // Whoever asks later sees what is new, even if somebody gave up in the meantime.
    let given_up = request(&server, "/api/projects", "localhost");
    assert!(timeout(Duration::from_millis(10), given_up).await.is_err());
    storage.storage.insert("new.kicad_pro", "{}");
    assert_eq!(get::<Vec<ProjectEntry>>(&server, "/api/projects").await.len(), 4);
    assert!(storage.searches.load(Ordering::Relaxed) <= 4);
}

#[tokio::test]
async fn viewer_limit() {
    let mut options = options();
    options.limits.viewers = 1;
    let address = listen(router(storage(), options)).await;
    let first = connect(&address, None).await.unwrap();
    assert_eq!(connect(&address, None).await.unwrap_err(), 503);
    drop(first);
    let wait = async {
        while connect(&address, None).await.is_err() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(LONG, wait).await.unwrap();
}

/// More connections than allowed wait for another to be closed.
#[tokio::test]
async fn connection_limit() {
    let mut options = options();
    options.limits.connections = 1;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, storage(), options));

    let request = b"GET /api/session HTTP/1.1\r\nhost: localhost\r\n\r\n";
    let mut buffer = [0; 1_000];
    let mut first = TcpStream::connect(address).await.unwrap();
    first.write_all(request).await.unwrap();
    assert!(timeout(LONG, first.read(&mut buffer)).await.unwrap().unwrap() > 0);

    let mut second = TcpStream::connect(address).await.unwrap();
    second.write_all(request).await.unwrap();
    let read = timeout(Duration::from_millis(100), second.read(&mut buffer));
    assert!(read.await.is_err());
    drop(first);
    assert!(timeout(LONG, second.read(&mut buffer)).await.unwrap().unwrap() > 0);
}

/// Sending a request very slowly does not keep a connection open, and neither does sending none
/// after the first. Time only passes here when there is nothing else to do.
#[tokio::test(start_paused = true)]
async fn slow_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, storage(), options()));

    let request = "GET /api/session HTTP/1.1\r\nhost: localhost\r\n\r\n";
    for (start, rest) in [("GET / HTTP/1.1\r\n", "a: b\r\n"), (request, "")] {
        let (mut reader, mut writer) = TcpStream::connect(address).await.unwrap().into_split();
        writer.write_all(start.as_bytes()).await.unwrap();
        let start = Instant::now();
        let slow = tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(5)).await;
                if writer.write_all(rest.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
        let mut buffer = Vec::new();
        // This can also fail, depending on what the server did not read.
        let _ = timeout(LONG * 10, reader.read_to_end(&mut buffer)).await.unwrap();
        let time = start.elapsed().as_secs();
        assert!((30..45).contains(&time), "{time}");
        slow.abort();
    }
}

/// A viewer that does not answer is given up, even if there is something to send to it all the
/// time. Time only passes here when there is nothing else to do.
#[tokio::test(start_paused = true)]
async fn silent_viewers() {
    let storage = storage();
    let options = ServerOptions { poll_interval: Duration::from_secs(1), ..options() };
    let mut socket = connect(&listen(router(storage.clone(), options)).await, None).await.unwrap();
    for turn in 0..50 {
        storage.insert(PROJECT, if turn % 2 == 0 { "{" } else { "{}" });
        sleep(Duration::from_secs(4)).await;
    }
    // Nothing was answered before this.
    let mut messages = Vec::new();
    let end = timeout(LONG, socket.get_mut().read_to_end(&mut messages)).await;
    end.expect("the server closed the connection").unwrap();
    assert!(messages.len() > 500, "{}", messages.len());
}

#[tokio::test]
async fn odd_messages() {
    let server = router(storage(), options());
    let address = listen(server.clone()).await;

    // Pages of others are not let in, nor those that somebody on the way could have changed.
    let https = listen(router(storage(), ServerOptions { https: true, ..options() })).await;
    assert_eq!(connect(&https, Some(&format!("http://{https}"))).await.unwrap_err(), 403);
    assert!(connect(&https, Some(&format!("https://{https}"))).await.is_ok());
    assert_eq!(connect(&address, Some(&format!("https://{address}"))).await.unwrap_err(), 403);
    let port = address.rsplit(':').next().unwrap();
    let other_port = format!("http://127.0.0.1:{}", port.parse::<u16>().unwrap() ^ 1);
    for origin in ["http://example.com", "null", other_port.as_str()] {
        assert_eq!(connect(&address, Some(origin)).await.unwrap_err(), 403, "{origin}");
    }

    let mut socket = connect(&address, None).await.unwrap();
    let project = receive_project(&server, &mut socket).await;
    let sheet = "none".to_owned();
    let position = project.position.clone();
    send(&mut socket, &ClientMessage::Watch { sheet: sheet.clone(), position }).await;
    assert_eq!(receive_message(&mut socket).await, ServerMessage::Gone { sheet });
    let mut other = project.position;
    other.instance = "something else".to_owned();
    watch(&mut socket, &other).await;
    let reload = ServerMessage::Reload { sheet: ROOT.to_owned() };
    assert_eq!(receive_message(&mut socket).await, reload);
    send(&mut socket, &ClientMessage::Unwatch { sheet: ROOT.to_owned() }).await;

    // What is not a message ends the connection.
    for bad in [Message::Text("what".into()), Message::Binary(vec![1].into())] {
        let mut socket = connect(&address, None).await.unwrap();
        receive_project(&server, &mut socket).await;
        socket.send(bad).await.unwrap();
        let end = timeout(LONG, async {
            while let Some(Ok(message)) = socket.next().await {
                assert!(message.is_ping() || message.is_close(), "{message:?}");
            }
        });
        end.await.unwrap();
    }
}
