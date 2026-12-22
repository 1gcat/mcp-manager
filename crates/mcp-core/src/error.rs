use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Yaml(#[from] serde_yaml_ng::Error),
    #[error(transparent)]
    Toml(#[from] toml_edit::TomlError),
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("Git error: {0}")]
    Git(String),
}

impl From<ureq::Error> for AppError {
    fn from(err: ureq::Error) -> Self {
        Self::Http(err.to_string())
    }
}

impl Serialize for AppError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl AppError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, AppError::Io(err) if err.kind() == std::io::ErrorKind::NotFound)
    }
}

pub type AppResult<T> = Result<T, AppError>;
