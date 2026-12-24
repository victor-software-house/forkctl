use std::path::Path;
use std::str;

use anyhow::Result;
use ctl_core::input::Input;

use crate::error::{AppResult, DomainError};
use crate::manifest::Manifest;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum ManifestFormat {
    Yaml,
    Json,
}

impl ManifestFormat {
    pub(crate) fn from_path(path: &Path) -> AppResult<Self> {
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("yaml" | "yml") => Ok(Self::Yaml),
            Some("json") => Ok(Self::Json),
            extension => Err(DomainError::manifest_invalid(format!(
                "manifest path must end in .yaml, .yml, or .json, found {}",
                extension.unwrap_or("no extension")
            ))
            .into()),
        }
    }

    pub(crate) fn parse(self, bytes: &[u8], path: &Path) -> AppResult<Manifest> {
        match self {
            Self::Yaml => {
                let text = str::from_utf8(bytes).map_err(|error| {
                    DomainError::manifest_invalid(format!(
                        "YAML manifest {} is not UTF-8: {error}",
                        path.display()
                    ))
                })?;
                Input::new(path.display().to_string(), text)
                    .parse()
                    .map_err(|error| DomainError::manifest_invalid(error.to_string()).into())
            }
            Self::Json => serde_json::from_slice(bytes).map_err(|error| {
                DomainError::manifest_invalid(format!(
                    "parse JSON manifest {}: {error}",
                    path.display()
                ))
                .into()
            }),
        }
    }

    pub(crate) fn serialize(self, manifest: &Manifest) -> Result<Vec<u8>> {
        let mut bytes = match self {
            Self::Yaml => {
                let options = serde_saphyr::ser_options! {
                    indent_step: 2,
                    compact_list_indent: false,
                    tagged_enums: false,
                    prefer_block_scalars: true,
                    yaml_12: true,
                };
                serde_saphyr::to_string_with_options(manifest, options)?.into_bytes()
            }
            Self::Json => serde_json::to_vec_pretty(manifest)?,
        };
        if !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        Ok(bytes)
    }
}

#[cfg(test)]
// ast-grep-ignore: inline-test-module -- TODO(FRK-045)
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::manifest::SCHEMA;

    // ast-grep-ignore: include-parent-path -- TODO(FRK-045)
    const EXAMPLE: &str = include_str!("../examples/fork.yaml");

    #[test]
    fn yaml_and_json_round_trip_the_same_manifest_deterministically() {
        let yaml_path = Path::new("fork.yaml");
        let json_path = Path::new("fork.json");
        let manifest = ManifestFormat::Yaml
            .parse(EXAMPLE.as_bytes(), yaml_path)
            .unwrap();
        let yaml = ManifestFormat::Yaml.serialize(&manifest).unwrap();
        assert_eq!(
            yaml,
            ManifestFormat::Yaml
                .serialize(&ManifestFormat::Yaml.parse(&yaml, yaml_path).unwrap())
                .unwrap()
        );
        let json = ManifestFormat::Json.serialize(&manifest).unwrap();
        let from_json = ManifestFormat::Json.parse(&json, json_path).unwrap();
        assert_eq!(
            serde_json::to_value(&manifest).unwrap(),
            serde_json::to_value(from_json).unwrap()
        );
    }

    #[rstest]
    #[case::yaml(ManifestFormat::Yaml)]
    #[case::json(ManifestFormat::Json)]
    fn round_trips_trailers(#[case] format: ManifestFormat) {
        let source = EXAMPLE.replacen(
            "    drop_when: Upstream provides the required behavior.\n",
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "    drop_when: Upstream provides the required behavior.\n    trailers:\n      - key: Co-authored-by\n        value: Ada <ada@example.com>\n",
            1,
        );
        let manifest = ManifestFormat::Yaml
            .parse(source.as_bytes(), Path::new("fork.yaml"))
            .unwrap();
        let trailer = &manifest.patches[0].trailers[0];
        assert_eq!(
            (trailer.key.as_str(), trailer.text.as_str()),
            ("Co-authored-by", "Ada <ada@example.com>")
        );
        assert_eq!(manifest.patches[1].trailers, Vec::new());
        let bytes = format.serialize(&manifest).unwrap();
        let read = format.parse(&bytes, Path::new("fork")).unwrap();
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            serde_json::to_value(&manifest).unwrap()
        );
        let json = serde_json::to_value(&manifest).unwrap();
        assert!(json["patches"][1].get("trailers").is_none(), "{json}");
    }

    #[test]
    fn rejects_ambiguous_yaml_features() {
        let path = Path::new("fork.yaml");
        let schema = format!("schema: {SCHEMA}\n");
        assert!(EXAMPLE.contains(&schema));
        let duplicate = EXAMPLE.replacen(&schema, &schema.repeat(2), 1);
        let duplicate_err = ManifestFormat::Yaml
            .parse(duplicate.as_bytes(), path)
            .unwrap_err();
        assert!(!duplicate_err.to_string().is_empty(), "{duplicate_err}");

        let merged = EXAMPLE.replacen(
            "downstream:\n",
            // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
            "downstream:\n  <<: { remote: origin }\n",
            1,
        );
        let merged_err = ManifestFormat::Yaml
            .parse(merged.as_bytes(), path)
            .unwrap_err();
        assert!(!merged_err.to_string().is_empty(), "{merged_err}");

        // ast-grep-ignore: no-escaped-newline -- TODO(FRK-045)
        let multiple = format!("{EXAMPLE}\n---\n{schema}");
        let multiple_err = ManifestFormat::Yaml
            .parse(multiple.as_bytes(), path)
            .unwrap_err();
        assert!(!multiple_err.to_string().is_empty(), "{multiple_err}");
    }

    #[test]
    fn accepts_anchors_and_aliases() {
        let anchored = EXAMPLE
            .replacen(
                "drop_when: Upstream provides the required behavior.\n",
                "drop_when: &drop Upstream provides the required behavior.\n",
                1,
            )
            .replacen(
                "drop_when: The downstream fork is retired.\n",
                "drop_when: *drop\n",
                1,
            );
        let manifest = ManifestFormat::Yaml
            .parse(anchored.as_bytes(), Path::new("fork.yaml"))
            .unwrap();
        assert_eq!(manifest.patches[1].drop_when, manifest.patches[0].drop_when);
    }

    #[test]
    fn extension_selects_the_codec_without_sniffing() {
        assert_eq!(
            ManifestFormat::from_path(Path::new("fork.yaml")).unwrap(),
            ManifestFormat::Yaml
        );
        assert_eq!(
            ManifestFormat::from_path(Path::new("fork.yml")).unwrap(),
            ManifestFormat::Yaml
        );
        assert_eq!(
            ManifestFormat::from_path(Path::new("fork.json")).unwrap(),
            ManifestFormat::Json
        );
        assert_eq!(
            ManifestFormat::from_path(Path::new("fork.toml"))
                .unwrap_err()
                .to_string(),
            "manifest path must end in .yaml, .yml, or .json, found toml"
        );
        assert_eq!(
            ManifestFormat::from_path(Path::new("fork"))
                .unwrap_err()
                .to_string(),
            "manifest path must end in .yaml, .yml, or .json, found no extension"
        );
    }
}
