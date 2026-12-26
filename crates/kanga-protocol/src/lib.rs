//! What a server and its viewers send each other.
//!
//! Everything is JSON, except scenes and the changes to them, which are in the transfer formats of
//! `kanga-scene`. The server has these requests, whose parameters are in the query:
//!
//! | Request | Parameters | Response |
//! |---|---|---|
//! | `GET /api/session` | | [`SessionInfo`] |
//! | `GET /api/projects` | | A list of [`ProjectEntry`] |
//! | `GET /api/project` | `project` | [`ProjectInfo`] |
//! | `GET /api/scene` | `project`, `sheet` | A scene |
//! | `GET /api/live` | `project` | A WebSocket |
//!
//! `project` is a [`ProjectEntry::path`] and `sheet` a [`SheetInfo::id`]. The [`Position`] of a
//! scene is in the headers [`INSTANCE_HEADER`] and [`REVISION_HEADER`]. Errors have a status other
//! than 200 and an [`ErrorInfo`].
//!
//! # Following a project
//!
//! On the WebSocket, the server first sends since when all about the
//! [project](ServerMessage::Project) but its scenes is as it is now, and again each time that
//! changes. If what a viewer has is older, it requests the [`ProjectInfo`] again. To follow a
//! sheet, it:
//!
//! 1. Requests its scene.
//! 2. Sends [`Watch`](ClientMessage::Watch) with the position it got with that.
//! 3. Applies the changes that come as [binary messages](SceneUpdate), in the order they come. The
//!    server starts with those since that position, so none are missed.
//!
//! If the server answers [`Reload`](ServerMessage::Reload), it has forgotten that position or too
//! much has changed since, and the viewer starts over. The same steps work after the connection was
//! lost: with the last position it has, a viewer can skip the first.
//!
//! A server closes the connection if a message is not one of these, is larger than 16 KiB, or asks
//! to follow more than 64 sheets at the same time. It also does if a viewer does not answer pings
//! for about a minute; browsers answer them by themselves.

use {
    serde::{Deserialize, Serialize},
    std::{
        error::Error,
        fmt::{self, Display, Formatter},
    },
};

/// The version of the protocol. Viewers only work with servers of the same version.
pub const PROTOCOL_VERSION: u32 = 1;

/// The header with the [instance](Position::instance) of a scene.
pub const INSTANCE_HEADER: &str = "kanga-instance";

/// The header with the [revision](Position::revision) of a scene.
pub const REVISION_HEADER: &str = "kanga-revision";

/// What a server says about itself and what its user can do.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// The server's [`PROTOCOL_VERSION`].
    pub protocol_version: u32,

    /// What the user can do.
    pub permissions: Vec<Permission>,
}

/// Something that a user can be allowed to do.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Permission {
    /// See projects.
    View,
}

/// Why a request failed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorInfo {
    /// The reason, for people.
    pub error: String,
}

/// A project that can be opened.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEntry {
    /// The path of the project file in the server's storage.
    pub path: String,

    /// The project's name.
    pub name: String,
}

/// A revision of a project.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    /// Tells revisions with the same number apart, as the numbers start over when a server opens
    /// the project again.
    pub instance: String,

    /// The number. It only rises.
    pub revision: u64,
}

/// What there is to know about an open project, besides its scenes.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    /// The revision that this is.
    #[serde(flatten)]
    pub position: Position,

    /// The project's name.
    pub name: String,

    /// Why the project, or a schematic that could be read before, could not be loaded when it last
    /// changed, or `null`. All else is then from before that.
    pub error: Option<String>,

    /// What went wrong while the project was loaded, for people. The rest of it did load.
    pub problems: Vec<String>,

    /// The sheets, in the order of their pages.
    pub sheets: Vec<SheetInfo>,
}

/// One use of a sheet in a project.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetInfo {
    /// What tells the sheet from others of the project. Viewers should not look into it.
    pub id: String,

    /// The name to show.
    pub name: String,

    /// The page number, which can be any text.
    pub page: String,

    /// The path of the file in the server's storage.
    pub file: String,

    /// The ID of the sheet that this one is in, or `null` for a top-level sheet.
    pub parent: Option<String>,

    /// The width and height of the page in millimeters, or `null` if the file could not be read.
    pub size: Option<[f64; 2]>,
}

/// What a viewer sends on the WebSocket, as text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "type")]
pub enum ClientMessage {
    /// Follow a sheet, whose scene the viewer has. This replaces an earlier one for the same sheet.
    Watch {
        /// The [`SheetInfo::id`].
        sheet: String,

        /// The position of the scene.
        #[serde(flatten)]
        position: Position,
    },

    /// Stop following a sheet.
    Unwatch {
        /// The [`SheetInfo::id`].
        sheet: String,
    },
}

/// What a server sends on the WebSocket, as text.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "type")]
pub enum ServerMessage {
    /// The last revision in which something about the project changed, other than its scenes. A
    /// [`ProjectInfo`] from before it, or of another [instance](Position::instance), is out of
    /// date.
    Project(Position),

    /// The viewer has to request the scene of a sheet again. The server no longer follows it for
    /// the viewer.
    Reload {
        /// The [`SheetInfo::id`].
        sheet: String,
    },

    /// A sheet that the viewer follows is no longer in the project.
    Gone {
        /// The [`SheetInfo::id`].
        sheet: String,
    },
}

/// A change to the scene of a sheet, which a server sends as a binary message: the length of
/// [`UpdateHeader`] as JSON, in four bytes with the lowest first, the header, and the change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SceneUpdate<'a> {
    /// What the change is for.
    pub header: UpdateHeader,

    /// The change, as `SceneChange::encode` in `kanga-scene` makes it.
    pub change: &'a [u8],
}

/// What a [`SceneUpdate`] is for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateHeader {
    /// The [`SheetInfo::id`].
    pub sheet: String,

    /// The change is for the scene as it was from this revision on, until
    /// [`revision`](Self::revision).
    pub from: u64,

    /// The revision that the change leads to.
    pub revision: u64,
}

/// A message that is not a [`SceneUpdate`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidUpdate;

impl Display for InvalidUpdate {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("not an update of a scene")
    }
}

impl Error for InvalidUpdate {}

impl<'a> SceneUpdate<'a> {
    /// Turns the update into a message.
    pub fn encode(&self) -> Vec<u8> {
        let header = serde_json::to_vec(&self.header).expect("text and numbers are valid JSON");
        let length = u32::try_from(header.len()).expect("IDs of sheets are less than 4 GB");
        [&length.to_le_bytes(), header.as_slice(), self.change].concat()
    }

    /// Reads what [`encode`](Self::encode) wrote.
    pub fn decode(message: &'a [u8]) -> Result<Self, InvalidUpdate> {
        let (length, rest) = message.split_first_chunk().ok_or(InvalidUpdate)?;
        let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| InvalidUpdate)?;
        let (header, change) = rest.split_at_checked(length).ok_or(InvalidUpdate)?;
        let header = serde_json::from_slice(header).map_err(|_| InvalidUpdate)?;
        Ok(Self { header, change })
    }
}
