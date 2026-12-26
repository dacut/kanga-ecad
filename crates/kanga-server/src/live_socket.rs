//! Following projects.

use {
    crate::{
        Server,
        api::{Parameters, ProjectQuery, host, open, project_info},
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
    kanga_live::{Position, SheetChanges},
    kanga_protocol::{ClientMessage, SceneUpdate, ServerMessage, UpdateHeader},
    std::{collections::BTreeMap, future::ready, time::Duration},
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
        let _ =
            Viewer { socket, project, info_revision: None, watched: BTreeMap::new() }.run().await;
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

    /// The [`info_revision`](kanga_live::LiveProject::info_revision) of what the viewer knows.
    info_revision: Option<u64>,

    /// The sheets that the viewer follows, by ID, with the last position it has of each.
    watched: BTreeMap<String, Position>,
}

impl Viewer {
    async fn run(mut self) -> Result<(), Closed> {
        let mut pings = interval(PING_INTERVAL);
        pings.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Not how long the viewer was silent, since a slow one may still be busy with what it got.
        let mut unanswered = 0;
        loop {
            // One at a time, so that the viewer is listened to in between, and so that a slow one
            // gets what is the latest by then.
            let is_sending = self.send_next().await?;
            if is_sending {
                unanswered = 0;
            }
            select! {
                biased;
                message = self.socket.recv() => {
                    unanswered = 0;
                    match message {
                        Some(Ok(Message::Text(text))) => self.receive(&text)?,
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

    /// Sends the first thing that the viewer is missing of the latest revision. Gives whether there
    /// was any.
    async fn send_next(&mut self) -> Result<bool, Closed> {
        // The viewer may already know of it from another request.
        let project = self.project.refresh().clone();
        if self.info_revision != Some(project.info_revision()) {
            self.tell(&ServerMessage::Project(project_info(&project))).await?;
            self.info_revision = Some(project.info_revision());
            return Ok(true);
        }

        let missing = self.watched.iter().find_map(|(sheet, &seen)| {
            let changes = project.changes_since(sheet, seen);
            (changes != Some(SheetChanges::None)).then(|| (sheet.clone(), changes))
        });
        let Some((sheet, changes)) = missing else { return Ok(false) };
        match changes {
            Some(SheetChanges::Steps([step, ..])) => {
                let (from, revision) = (step.from, step.revision);
                let header = UpdateHeader { sheet: sheet.clone(), from, revision };
                let update = SceneUpdate { header, change: &step.change };
                self.send(Message::Binary(update.encode().into())).await?;
                let instance = project.position().instance;
                self.watched.insert(sheet, Position { instance, revision });
            }
            // There are no steps without any, but the scene is always right.
            Some(SheetChanges::Reload | SheetChanges::Steps([]) | SheetChanges::None) => {
                self.watched.remove(&sheet);
                self.tell(&ServerMessage::Reload { sheet }).await?;
            }
            None => {
                self.watched.remove(&sheet);
                self.tell(&ServerMessage::Gone { sheet }).await?;
            }
        }
        Ok(true)
    }

    async fn tell(&mut self, message: &ServerMessage) -> Result<(), Closed> {
        let text = serde_json::to_string(message).map_err(|_| Closed)?;
        self.send(Message::Text(text.into())).await
    }

    async fn send(&mut self, message: Message) -> Result<(), Closed> {
        match timeout(TIMEOUT, self.socket.send(message)).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(Closed),
        }
    }
}
