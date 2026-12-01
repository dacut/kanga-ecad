//! The package manifest, `META-INF/manifest.json`.

use kanga_kicad_json::Json;

/// The manifest format this crate writes, and the newest it reads.
pub(crate) const FORMAT: i64 = 1;

/// What a package says about itself.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Manifest {
    /// The manifest format.
    pub format: i64,

    /// The project file's path.
    pub project: Option<String>,

    /// Every file in the package (other than the package's own `mimetype` and `META-INF`).
    pub files: Vec<String>,
}

impl Manifest {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let json = Json::parse(text).map_err(|e| e.to_string())?;
        let format = json.get("format").and_then(Json::as_i64).ok_or("no format number")?;
        let project = json.get("project").and_then(Json::as_str).map(str::to_owned);

        let files = json
            .get("files")
            .and_then(Json::as_array)
            .ok_or("no file list")?
            .iter()
            .map(|file| file.as_str().map(str::to_owned).ok_or("a file that is not a path"))
            .collect::<Result<_, _>>()?;

        Ok(Self { format, project, files })
    }

    pub(crate) fn to_json(&self) -> String {
        let mut json = Json::object();
        json.set(&["format"], self.format.into());
        json.set(&["generator"], concat!("kanga-kicad-package ", env!("CARGO_PKG_VERSION")).into());

        if let Some(project) = &self.project {
            json.set(&["project"], project.as_str().into());
        }

        json.set(&["files"], Json::Array(self.files.iter().map(|f| f.as_str().into()).collect()));
        json.to_kicad_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let manifest = Manifest {
            format: FORMAT,
            project: Some("demo.kicad_pro".into()),
            files: vec!["demo.kicad_pro".into(), "sub/a.kicad_sch".into()],
        };
        let text = manifest.to_json();
        assert!(text.contains("\"generator\": \"kanga-kicad-package"));
        assert_eq!(Manifest::parse(&text), Ok(manifest));

        assert!(Manifest::parse("{}").is_err());
        assert!(Manifest::parse(r#"{"format": 1, "files": [3]}"#).is_err());
        assert!(Manifest::parse("not json").is_err());
    }
}
