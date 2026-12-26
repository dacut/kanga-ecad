use {
    axum::{
        Json,
        http::StatusCode,
        response::{IntoResponse, Response},
    },
    kanga_kicad_common::OverBudget,
    kanga_kicad_project::{FileError, FileErrorKind, LoadError},
    kanga_protocol::ErrorInfo,
};

/// The most bytes that a message has. Every viewer of a project gets why it failed.
const MAX_MESSAGE: usize = 4_000;

/// Why a request failed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ApiError {
    pub(crate) status: StatusCode,
    pub(crate) message: String,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, message: impl Into<String>) -> Self {
        let mut message = message.into();
        // Paths and what files say can be in it.
        if message.len() > MAX_MESSAGE {
            message.truncate(message.floor_char_boundary(MAX_MESSAGE));
            message.shrink_to_fit();
            message.push_str("...");
        }
        Self { status, message }
    }

    /// Whether the same may work later, though nothing changes.
    pub(crate) fn is_temporary(&self) -> bool {
        self.status == StatusCode::SERVICE_UNAVAILABLE
    }
}

impl From<FileError> for ApiError {
    fn from(error: FileError) -> Self {
        let status = match error.kind {
            FileErrorKind::InvalidPath => StatusCode::BAD_REQUEST,
            FileErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
            FileErrorKind::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            FileErrorKind::NotText => StatusCode::UNPROCESSABLE_ENTITY,
            FileErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self::new(status, error.to_string())
    }
}

impl From<LoadError> for ApiError {
    fn from(error: LoadError) -> Self {
        match error {
            LoadError::Unreadable(error) => error.into(),
            LoadError::TooLarge(_) => Self::new(StatusCode::PAYLOAD_TOO_LARGE, error.to_string()),
            _ => Self::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()),
        }
    }
}

impl From<OverBudget> for ApiError {
    fn from(error: OverBudget) -> Self {
        let message = format!("the project cannot be drawn: {error}");
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorInfo { error: self.message })).into_response()
    }
}
