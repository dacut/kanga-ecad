//! Following projects.

use {
    crate::{
        Server,
        api::{self, Parameters, ProjectQuery, host, open},
        error::ApiError,
        open::OpenProject,
    },
    axum::{
        extract::{
            State, WebSocketUpgrade,
            ws::{Message, WebSocket, rejection::WebSocketUpgradeRejection},
        },
        http::{HeaderMap, StatusCode, header},
        response::Response,
    },
    kanga_live::{LiveProject, Position, SheetChanges},
    kanga_protocol::{ClientMessage, SceneUpdate, ServerMessage, UpdateHeader},
    std::{collections::BTreeMap, future::ready, ops::Bound, time::Duration},
    tokio::{
        select,
        time::{MissedTickBehavior, interval, timeout},
    },
};

/// The most bytes in a message from a viewer.
const MAX_MESSAGE_BYTES: usize = 16 << 10;

/// The most sheets that a viewer can follow at the same time.
const MAX_WATCHED: usize = 64;

/// How often to check that a viewer is still there.
const PING_INTERVAL: Duration = Duration::from_secs(20);

/// How many of these checks in a row a viewer can leave without any answer.
const MAX_UNANSWERED: u32 = 3;

/// How long a viewer can take to accept a message.
const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) async fn live(
    State(server): State<Server>,
    query: Parameters<ProjectQuery>,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    // Browsers let any page open a WebSocket to anywhere, and say which page it is.
    if !is_own_page(&headers, server.https) {
        let message = "only the server's own pages can use this";
        return Err(ApiError::new(StatusCode::FORBIDDEN, message));
    }
    let upgrade = upgrade.map_err(|error| ApiError::new(error.status(), error.body_text()))?;
    let Ok(place) = server.viewers.clone().try_acquire_owned() else {
        let message = "too many viewers are connected; try again later";
        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, message));
    };
    let project = open(&server, query).await?;
    let upgrade = upgrade.max_message_size(MAX_MESSAGE_BYTES).max_frame_size(MAX_MESSAGE_BYTES);
    Ok(upgrade.on_upgrade(|socket| async move {
        let _place = place;
        // There is nobody left to tell of an error.
        let _ = Viewer { socket, project, view: View::default() }.run().await;
    }))
}

/// Whether a request is from a page of this server, or not from a browser. With HTTPS, a page that
/// came with HTTP could be from anybody on the way.
fn is_own_page(headers: &HeaderMap, https: bool) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else { return true };
    let scheme = if https { "https://" } else { "http://" };
    let origin = origin.to_str().ok().and_then(|origin| origin.strip_prefix(scheme));
    match (origin, host(headers)) {
        (Some(origin), Some(host)) => origin.eq_ignore_ascii_case(host),
        _ => false,
    }
}

/// The connection to a viewer is no longer of use.
struct Closed;

/// Somebody who follows a project.
struct Viewer {
    socket: WebSocket,
    project: OpenProject,
    view: View,
}

/// What a viewer has of a project.
#[derive(Default)]
struct View {
    /// The [`info_revision`](LiveProject::info_revision) that the viewer was last told of.
    info_revision: Option<u64>,

    /// Whether that was the last message about the project. Then it is a sheet's turn.
    was_info: bool,

    /// The sheets that the viewer follows, by ID, with the last position it has of each.
    watched: BTreeMap<String, Position>,

    /// The sheet that the last message about one was for. The next is for one that comes after it,
    /// so that a sheet that changes all the time does not hold up the others.
    last_sheet: String,
}

impl Viewer {
    async fn run(mut self) -> Result<(), Closed> {
        let mut pings = interval(PING_INTERVAL);
        pings.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Not how long the viewer was silent, since a slow one may still be busy with what it got.
        // That the server can still send says nothing: it only means that there is room for more on
        // the way.
        let mut unanswered = 0;
        loop {
            // One at a time, so that the viewer is listened to in between, and so that a slow one
            // gets what is the latest by then.
            // The revision is not kept while the message is sent, which can take long.
            let next = self.view.next_message(&self.project.latest().live);
            let is_sending = next.is_some();
            if let Some(message) = next {
                self.send(message).await?;
            }
            select! {
                biased;
                message = self.socket.recv() => {
                    unanswered = 0;
                    match message {
                        Some(Ok(Message::Text(text))) => self.view.receive(&text)?,
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        Some(Ok(Message::Binary(_) | Message::Close(_)) | Err(_)) | None => {
                            return Err(Closed);
                        }
                    }
                }
                _ = pings.tick() => {
                    if unanswered == MAX_UNANSWERED {
                        return Err(Closed);
                    }
                    unanswered += 1;
                    self.send(Message::Ping(Default::default())).await?;
                }
                () = ready(()), if is_sending => {}
                has_more = self.project.changed() => {
                    if !has_more {
                        return self.send(Message::Close(None)).await;
                    }
                }
            }
        }
    }

    async fn send(&mut self, message: Message) -> Result<(), Closed> {
        match timeout(TIMEOUT, self.socket.send(message)).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Closed),
        }
    }
}

impl View {
    fn receive(&mut self, text: &str) -> Result<(), Closed> {
        match serde_json::from_str(text).map_err(|_| Closed)? {
            ClientMessage::Watch { sheet, position } => {
                // An instance that is not a UUID is none of this server's, so any other will do.
                let instance = position.instance.parse().unwrap_or_default();
                if self.watched.len() >= MAX_WATCHED && !self.watched.contains_key(&sheet) {
                    return Err(Closed);
                }
                self.watched.insert(sheet, Position { instance, revision: position.revision });
            }
            ClientMessage::Unwatch { sheet } => {
                self.watched.remove(&sheet);
            }
        }
        Ok(())
    }

    /// The next thing that the viewer is missing of a project, if any. Afterwards, it counts as
    /// sent.
    fn next_message(&mut self, project: &LiveProject) -> Option<Message> {
        let sheet = self.next_sheet(project);
        let info_revision = project.info_revision();
        if self.info_revision != Some(info_revision) && !(self.was_info && sheet.is_some()) {
            (self.info_revision, self.was_info) = (Some(info_revision), true);
            let position = Position { revision: info_revision, ..project.position() };
            return Some(text(&ServerMessage::Project(api::position(position))));
        }

        let sheet = sheet?;
        self.was_info = false;
        self.last_sheet.clone_from(&sheet);
        let changes = project.changes_since(&sheet, self.watched[&sheet]);
        if let Some(SheetChanges::Steps([step, ..])) = changes {
            let (from, revision) = (step.from, step.revision);
            let header = UpdateHeader { sheet: sheet.clone(), from, revision };
            let update = SceneUpdate { header, change: &step.change }.encode();
            self.watched.insert(sheet, Position { revision, ..project.position() });
            return Some(Message::Binary(update.into()));
        }

        // Until the viewer has the scene, there is nothing to follow.
        self.watched.remove(&sheet);
        let is_gone = changes.is_none();
        Some(text(&if is_gone {
            ServerMessage::Gone { sheet }
        } else {
            ServerMessage::Reload { sheet }
        }))
    }

    /// The first sheet after the last that is not as the viewer has it.
    fn next_sheet(&self, project: &LiveProject) -> Option<String> {
        let last = self.last_sheet.as_str();
        let later = self.watched.range::<str, _>((Bound::Excluded(last), Bound::Unbounded));
        let others = self.watched.range::<str, _>((Bound::Unbounded, Bound::Included(last)));
        let is_missing = |(sheet, seen): &(&String, &Position)| {
            project.changes_since(sheet, **seen) != Some(SheetChanges::None)
        };
        later.chain(others).find(is_missing).map(|(sheet, _)| sheet.clone())
    }
}

fn text(message: &ServerMessage) -> Message {
    let text = serde_json::to_string(message).expect("what the protocol has is valid JSON");
    Message::Text(text.into())
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::Uuid,
        kanga_kicad_design::DesignOptions,
        kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
    };

    /// A project with sheets `a`, `b`, and `c`, all of which have this name and a wire of this
    /// length. They are so small that viewers load them again instead of getting a change.
    fn project(name: u64) -> kanga_live::View {
        let (sheets, mut files) = (["a", "b", "c"], MemoryFiles::new());
        for sheet in sheets {
            let text = format!(
                r#"(kicad_sch (version 20261123) (generator "eeschema")
                    (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols)
                    (wire (pts (xy 0 0) (xy {name} 0))
                        (uuid "00000000-0000-0000-0000-000000000002")))"#
            );
            files.insert(sheet, text);
        }
        let roots = sheets.map(|sheet| {
            format!(r#"{{"uuid": "{}", "name": "{name}", "filename": "{sheet}"}}"#, Uuid::NIL)
        });
        let roots = roots.join(", ");
        files.insert(
            "p.kicad_pro",
            format!(r#"{{"schematic": {{"top_level_sheets": [{roots}]}}}}"#),
        );
        let project = Project::load(&files, "p.kicad_pro", &LoadOptions::default()).unwrap();
        kanga_live::View::new(&project, &DesignOptions::default()).unwrap()
    }

    fn watch(view: &mut View, sheet: &str, position: Position) {
        let position = api::position(position);
        let message = ClientMessage::Watch { sheet: sheet.to_owned(), position };
        assert!(view.receive(&serde_json::to_string(&message).unwrap()).is_ok());
    }

    /// What the next message is about.
    fn next(view: &mut View, project: &LiveProject) -> String {
        let Some(Message::Text(text)) = view.next_message(project) else {
            return "nothing".to_owned();
        };
        match serde_json::from_str(&text).unwrap() {
            ServerMessage::Project(position) => format!("project {}", position.revision),
            ServerMessage::Reload { sheet } => sheet,
            ServerMessage::Gone { sheet } => format!("no {sheet}"),
        }
    }

    /// All sheets get their turn, even if all of them and the project change before each message.
    #[test]
    fn taking_turns() {
        let first = LiveProject::new(Uuid([1; 16]), project(1));
        let mut view = View::default();
        assert_eq!(next(&mut view, &first), "project 1");
        assert_eq!(next(&mut view, &first), "nothing");
        for sheet in ["a", "b", "c", "d"] {
            watch(&mut view, sheet, first.position());
        }
        assert_eq!(next(&mut view, &first), "no d");
        assert_eq!(next(&mut view, &first), "nothing");

        let mut latest = first;
        let mut order = Vec::new();
        for name in 2..10 {
            latest = latest.updated(project(name)).unwrap();
            let message = next(&mut view, &latest);
            if !message.starts_with("project") {
                watch(&mut view, &message, latest.position());
            }
            order.push(message);
        }
        let project = |revision| format!("project {revision}");
        let expected = [
            project(2),
            "a".to_owned(),
            project(4),
            "b".to_owned(),
            project(6),
            "c".to_owned(),
            project(8),
            "a".to_owned(),
        ];
        assert_eq!(order, expected);

        // Then it catches up, and is told of the project once.
        let rest: Vec<_> = (0..4).map(|_| next(&mut view, &latest)).collect();
        assert_eq!(rest, [project(9).as_str(), "b", "c", "nothing"]);
    }
}
