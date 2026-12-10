//! Request bodies for creating and editing challenges.

use std::collections::BTreeMap;

use serde::Deserialize;
use utoipa::ToSchema;

use super::patch::Patch;
use crate::error::{Error, FieldError};
use crate::model::{
    ChallengeChange, ChallengeSettings, Difficulty, LifecycleChange, SettingsChange, Visibility,
};

const MIN_NAME_CHARS: usize = 3;
const MAX_NAME_CHARS: usize = 255;
const MAX_MARKDOWN_CHARS: usize = 50_000;
const MAX_TAG_CHARS: usize = 255;
const MAX_URL_CHARS: usize = 2_000;
const MAX_IMAGERY_ID_CHARS: usize = 255;
const MAX_METADATA_KEYS: usize = 50;
const MAX_METADATA_KEY_CHARS: usize = 255;
const MAX_METADATA_BYTES: usize = 64 * 1024;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewChallenge {
    /// The challenge's title, 3 to 255 characters. Doesn't have to be unique.
    name: String,
    /// What the challenge is about, in Markdown.
    description: String,
    /// What mappers should do on each task, in Markdown. `{{property}}` is replaced with the
    /// task's value for that property.
    instruction: String,
    /// How hard the tasks are, as a hint for mappers.
    difficulty: Difficulty,
    /// The changeset comment that editors suggest to mappers, up to 255 characters.
    changeset_comment: String,
    /// The changeset `source` tag that editors suggest, up to 255 characters.
    #[serde(default)]
    changeset_source: Option<String>,
    /// A link to more information about the challenge, such as an organized editing page.
    #[serde(default)]
    info_url: Option<String>,
    /// The recommended imagery to use when working on this challenge. The string must either
    /// be an [editor layer index](https://github.com/osmlab/editor-layer-index) id, or a URL
    /// template for a raster tile server (XYZ, TMS, WMS) using ELI's placeholder syntax.
    #[serde(default)]
    imagery: Option<String>,
    /// Metadata that authors can add to the challenge for clients to read. These fields
    /// are not interpreted by the backend. Keys should be namespaced to avoid collisions
    /// (e.g. `maproulette.org/overpass_query` or `example.com/internal_mr_challenge_type`).
    /// Must have at most 50 keys and be at most 64 KB when serialized.
    #[serde(default)]
    metadata: BTreeMap<String, String>,
}

impl NewChallenge {
    pub fn parse(self) -> Result<ChallengeSettings, Error> {
        let mut e = Errors::default();
        let name = e.check("/name", name(self.name));
        let description = e.check("/description", required(markdown(Some(self.description))));
        let instruction = e.check("/instruction", required(markdown(Some(self.instruction))));
        let changeset_comment = e.check(
            "/changeset_comment",
            required(tag(Some(self.changeset_comment))),
        );
        let changeset_source = e.check("/changeset_source", tag(self.changeset_source));
        let info_url = e.check("/info_url", info_url(self.info_url));
        let imagery = e.check("/imagery", imagery(self.imagery));
        for key in self.metadata.keys() {
            e.0.extend(metadata_key(key));
        }
        e.0.extend(metadata_limits(&self.metadata));
        e.finish()?;
        Ok(ChallengeSettings {
            name: name.expect("checked"),
            description: description.expect("checked"),
            instruction: instruction.expect("checked"),
            difficulty: self.difficulty,
            changeset_comment: changeset_comment.expect("checked"),
            changeset_source: changeset_source.flatten(),
            info_url: info_url.flatten(),
            imagery: imagery.flatten(),
            metadata: self.metadata,
        })
    }
}

/// Omitted fields are not changed; pass `null` or an empty string explicitly to clear a field.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChallengePatch {
    /// The challenge's title; 3 to 255 characters. Can't be null.
    #[serde(default)]
    #[schema(value_type = String, required = false)]
    name: Patch<String>,
    /// Can't be null or empty.
    #[serde(default)]
    #[schema(value_type = String, required = false)]
    description: Patch<String>,
    /// Can't be null or empty.
    #[serde(default)]
    #[schema(value_type = String, required = false)]
    instruction: Patch<String>,
    /// Can't be null.
    #[serde(default)]
    #[schema(value_type = Difficulty, required = false)]
    difficulty: Patch<Difficulty>,
    /// Can't be null or empty.
    #[serde(default)]
    #[schema(value_type = String, required = false)]
    changeset_comment: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    changeset_source: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    info_url: Patch<String>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    imagery: Patch<String>,
    /// Merged into the existing metadata: a string sets a key and `null` deletes it (RFC 7396).
    #[serde(default)]
    #[schema(value_type = BTreeMap<String, Option<String>>, required = false)]
    metadata: Patch<BTreeMap<String, Option<String>>>,
    /// Can't be null.
    #[serde(default)]
    #[schema(value_type = Visibility, required = false)]
    visibility: Patch<Visibility>,
    /// Whether work on the challenge is paused. Can't be null.
    #[serde(default)]
    #[schema(value_type = bool, required = false)]
    paused: Patch<bool>,
    /// Setting `archived: true` archives the challenge, making it read-only. This cannot be undone,
    /// and requires admin permissions on the challenge. Any later attempt to edit the challenge will
    /// return 409. Other fields in the request that archives the challenge are still applied.
    #[serde(default)]
    #[schema(value_type = bool, required = false)]
    archived: Patch<bool>,
}

impl ChallengePatch {
    /// Doesn't check the metadata limits, since they apply after merging (`metadata_limits`).
    pub fn parse(self) -> Result<ChallengeChange, Error> {
        let mut e = Errors::default();
        let name = e.required("/name", self.name, name);
        let description = e.required("/description", self.description, |v| {
            required(markdown(Some(v)))
        });
        let instruction = e.required("/instruction", self.instruction, |v| {
            required(markdown(Some(v)))
        });
        let difficulty = e.required("/difficulty", self.difficulty, Ok);
        let changeset_comment = e.required("/changeset_comment", self.changeset_comment, |v| {
            required(tag(Some(v)))
        });
        let changeset_source = e.optional("/changeset_source", self.changeset_source, tag);
        let info_url = e.optional("/info_url", self.info_url, info_url);
        let imagery = e.optional("/imagery", self.imagery, imagery);
        let metadata = match self.metadata {
            Patch::Absent => BTreeMap::new(),
            Patch::Null => {
                e.check::<()>("/metadata", Err("can't be null".into()));
                BTreeMap::new()
            }
            Patch::Value(m) => m,
        };
        for key in metadata.keys() {
            e.0.extend(metadata_key(key));
        }
        let visibility = e.required("/visibility", self.visibility, Ok);
        let paused = e.required("/paused", self.paused, Ok);
        let archived = e.required("/archived", self.archived, Ok);
        e.finish()?;
        let settings = SettingsChange {
            name,
            description,
            instruction,
            difficulty,
            changeset_comment,
            changeset_source,
            info_url,
            imagery,
            metadata,
        };
        let lifecycle = LifecycleChange {
            visibility,
            paused,
            archived,
        };
        Ok(ChallengeChange {
            settings,
            lifecycle,
        })
    }
}

#[derive(Default)]
struct Errors(Vec<FieldError>);

impl Errors {
    fn check<T>(&mut self, pointer: &str, r: Result<T, String>) -> Option<T> {
        r.map_err(|message| self.0.push(FieldError::pointer(pointer, message)))
            .ok()
    }

    fn required<T>(
        &mut self,
        pointer: &str,
        value: Patch<T>,
        parse: impl FnOnce(T) -> Result<T, String>,
    ) -> Option<T> {
        match value {
            Patch::Absent => None,
            Patch::Null => self.check(pointer, Err("can't be null".into())),
            Patch::Value(v) => self.check(pointer, parse(v)),
        }
    }

    fn optional(
        &mut self,
        pointer: &str,
        value: Patch<String>,
        parse: fn(Option<String>) -> Text,
    ) -> Option<Option<String>> {
        if !value.is_set() {
            return None;
        }
        self.check(pointer, parse(value.into_option()))
    }

    fn finish(self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::Validation(self.0))
        }
    }
}

type Text = Result<Option<String>, String>;

fn required(text: Text) -> Result<String, String> {
    text?.ok_or_else(|| "must not be empty".into())
}

fn name(value: String) -> Result<String, String> {
    let value = value.trim();
    let n = value.chars().count();
    if !(MIN_NAME_CHARS..=MAX_NAME_CHARS).contains(&n) {
        return Err(format!(
            "must be {MIN_NAME_CHARS} to {MAX_NAME_CHARS} characters"
        ));
    }
    Ok(value.to_owned())
}

fn markdown(value: Option<String>) -> Text {
    let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > MAX_MARKDOWN_CHARS {
        return Err(format!("must be at most {MAX_MARKDOWN_CHARS} characters"));
    }
    Ok(Some(value))
}

fn line(value: Option<String>, max: usize) -> Text {
    let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if value.chars().count() > max {
        return Err(format!("must be at most {max} characters"));
    }
    if value.chars().any(char::is_control) {
        return Err("must be one line, without control characters".into());
    }
    Ok(Some(value.to_owned()))
}

fn tag(value: Option<String>) -> Text {
    line(value, MAX_TAG_CHARS)
}

fn info_url(value: Option<String>) -> Text {
    let Some(url) = line(value, MAX_URL_CHARS)? else {
        return Ok(None);
    };
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    if !rest.is_some_and(|r| !r.is_empty() && !r.starts_with('/')) || url.contains(' ') {
        return Err("must be an http:// or https:// URL".into());
    }
    Ok(Some(url))
}

fn imagery(value: Option<String>) -> Text {
    let Some(value) = line(value, MAX_URL_CHARS)? else {
        return Ok(None);
    };
    if value.contains(char::is_whitespace) {
        return Err("must not contain spaces".into());
    }
    let Some(rest) = value.strip_prefix("https://") else {
        // clients tell ids from URLs by the `https://` prefix, so ids can't have `/` or `:`.
        if value.contains(['/', ':']) {
            return Err("must be an editor layer index id, or a URL starting with https://".into());
        }
        if value.chars().count() > MAX_IMAGERY_ID_CHARS {
            return Err(format!(
                "an editor layer index id must be at most {MAX_IMAGERY_ID_CHARS} characters"
            ));
        }
        return Ok(Some(value));
    };
    if rest.is_empty() || rest.starts_with('/') {
        return Err("must be a URL with a host".into());
    }
    let has = |p: &str| value.contains(p);
    let tiles = (has("{zoom}") || has("{z}")) && has("{x}") && (has("{y}") || has("{-y}"));
    if !(tiles || has("{quadkey}") || has("{bbox}")) {
        return Err(
            "must be a tile URL template with {zoom}, {x} and {y} (or {-y}), or {quadkey}, \
             or a WMS URL template with {bbox}"
                .into(),
        );
    }
    Ok(Some(value))
}

fn metadata_key(key: &str) -> Option<FieldError> {
    let message = if key.is_empty() {
        "keys must not be empty"
    } else if key.chars().count() > MAX_METADATA_KEY_CHARS {
        "keys must be at most 255 characters"
    } else {
        return None;
    };
    Some(FieldError::pointer(
        format!("/metadata/{}", key.replace('~', "~0").replace('/', "~1")),
        message,
    ))
}

pub fn metadata_limits(metadata: &BTreeMap<String, String>) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if metadata.len() > MAX_METADATA_KEYS {
        errors.push(FieldError::pointer(
            "/metadata",
            format!("can have at most {MAX_METADATA_KEYS} keys"),
        ));
    }
    let bytes: usize = metadata.iter().map(|(k, v)| k.len() + v.len()).sum();
    if bytes > MAX_METADATA_BYTES {
        errors.push(FieldError::pointer(
            "/metadata",
            "can hold at most 64 KB of keys and values",
        ));
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The smallest valid new challenge, with `extra` merged in.
    fn new(extra: Value) -> Value {
        let mut body = json!({
            "name": "Fix websites",
            "description": "About",
            "instruction": "Check {{website}}",
            "difficulty": "easy",
            "changeset_comment": "#maproulette",
        });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    }

    fn create(body: Value) -> Result<ChallengeSettings, Vec<(String, String)>> {
        let body: NewChallenge = serde_json::from_value(body).unwrap();
        body.parse().map_err(errors)
    }

    fn change(body: Value) -> Result<ChallengeChange, Vec<(String, String)>> {
        let body: ChallengePatch = serde_json::from_value(body).unwrap();
        body.parse().map_err(errors)
    }

    fn errors(e: Error) -> Vec<(String, String)> {
        match e {
            Error::Validation(errors) => errors
                .into_iter()
                .map(|e| (e.pointer.unwrap(), e.message))
                .collect(),
            e => panic!("expected a validation error, got {e:?}"),
        }
    }

    fn pointers(r: Result<impl std::fmt::Debug, Vec<(String, String)>>) -> Vec<String> {
        r.unwrap_err().into_iter().map(|(p, _)| p).collect()
    }

    #[test]
    fn creates_with_the_required_settings() {
        let c = create(new(json!({"name": "  Fix websites "}))).unwrap();
        assert_eq!(c.name, "Fix websites");
        assert_eq!(c.changeset_source, None);
        assert!(c.metadata.is_empty());
    }

    #[test]
    fn creates_with_every_setting() {
        let c = create(json!({
            "name": "Fix websites",
            "description": "About\n",
            "instruction": "Check {{website}}",
            "difficulty": "easy",
            "changeset_comment": " #maproulette ",
            "changeset_source": "survey",
            "info_url": "https://wiki.openstreetmap.org/wiki/Organised_Editing",
            "imagery": "EsriWorldImagery",
            "metadata": {"maproulette.org/overpass_query": "nwr[shop]"},
        }))
        .unwrap();
        assert_eq!(
            c,
            ChallengeSettings {
                name: "Fix websites".into(),
                description: "About\n".into(),
                instruction: "Check {{website}}".into(),
                difficulty: Difficulty::Easy,
                changeset_comment: "#maproulette".into(),
                changeset_source: Some("survey".into()),
                info_url: Some("https://wiki.openstreetmap.org/wiki/Organised_Editing".into()),
                imagery: Some("EsriWorldImagery".into()),
                metadata: [("maproulette.org/overpass_query".into(), "nwr[shop]".into())].into(),
            }
        );
    }

    #[test]
    fn requires_the_essential_settings() {
        for field in [
            "description",
            "instruction",
            "difficulty",
            "changeset_comment",
        ] {
            let mut body = new(json!({}));
            body.as_object_mut().unwrap().remove(field);
            let err = serde_json::from_value::<NewChallenge>(body)
                .err()
                .unwrap_or_else(|| panic!("{field} not required"));
            assert!(err.to_string().contains(field), "{err}");
        }
        let blank = new(json!({"description": " ", "instruction": "", "changeset_comment": " "}));
        assert_eq!(
            pointers(create(blank)),
            ["/description", "/instruction", "/changeset_comment"]
        );
    }

    #[test]
    fn reports_every_invalid_field() {
        let r = create(new(json!({
            "name": "ab",
            "changeset_comment": "x".repeat(256),
            "info_url": "ftp://example.com",
            "imagery": "http://tiles.example.com/{z}/{x}/{y}.png",
            "metadata": {"": "x"},
        })));
        assert_eq!(
            pointers(r),
            [
                "/name",
                "/changeset_comment",
                "/info_url",
                "/imagery",
                "/metadata/"
            ]
        );
    }

    #[test]
    fn checks_name_length_in_characters() {
        assert!(create(new(json!({"name": "東京駅"}))).is_ok());
        assert!(create(new(json!({"name": "x".repeat(255)}))).is_ok());
        assert!(create(new(json!({"name": "x".repeat(256)}))).is_err());
        assert!(create(new(json!({"name": "  ab  "}))).is_err());
    }

    #[test]
    fn blank_optional_text_is_null() {
        let c = create(new(
            json!({"changeset_source": "", "info_url": " ", "imagery": " "}),
        ))
        .unwrap();
        assert_eq!(
            (c.changeset_source, c.info_url, c.imagery),
            (None, None, None)
        );
    }

    #[test]
    fn limits_markdown_length() {
        let long = "x".repeat(MAX_MARKDOWN_CHARS + 1);
        assert_eq!(
            pointers(create(new(json!({"instruction": long})))),
            ["/instruction"]
        );
    }

    #[test]
    fn tags_are_one_line() {
        assert!(create(new(json!({"changeset_comment": "a\nb"}))).is_err());
    }

    #[test]
    fn info_url_is_http_or_https() {
        for ok in ["http://example.com", "HTTPS://example.com/a?b=c"] {
            assert!(create(new(json!({"info_url": ok}))).is_ok(), "{ok}");
        }
        for bad in [
            "example.com",
            "https://",
            "https:///path",
            "javascript:alert(1)",
            "https://a b",
        ] {
            assert!(create(new(json!({"info_url": bad}))).is_err(), "{bad}");
        }
    }

    #[test]
    fn imagery_is_an_id_or_a_template() {
        for ok in [
            "EsriWorldImagery",
            "tf-cycle",
            "King_WA_2021",
            "fr.ign.bdortho",
            "https://tiles.example.com/{zoom}/{x}/{y}.png",
            "https://tiles.example.com/{z}/{x}/{-y}.png",
            "https://{switch:a,b}.tiles.example.com/{z}/{x}/{y}.png",
            "https://ecn.t0.tiles.virtualearth.net/tiles/a{quadkey}.jpeg",
            "https://wms.example.com/?SERVICE=WMS&BBOX={bbox}&WIDTH={width}&HEIGHT={height}",
        ] {
            assert!(create(new(json!({"imagery": ok}))).is_ok(), "{ok}");
        }
        for bad in [
            "http://tiles.example.com/{z}/{x}/{y}.png",
            "tms:https://tiles.example.com/{z}/{x}/{y}.png",
            "https://tiles.example.com/{z}/{x}.png",
            "https://tiles.example.com/tile.png",
            "https://",
            "Esri World Imagery",
            "a/b",
        ] {
            assert!(create(new(json!({"imagery": bad}))).is_err(), "{bad}");
        }
    }

    #[test]
    fn limits_metadata() {
        let many: BTreeMap<String, String> = (0..=MAX_METADATA_KEYS)
            .map(|i| (format!("k{i}"), "v".into()))
            .collect();
        assert_eq!(
            pointers(create(new(json!({"metadata": many})))),
            ["/metadata"]
        );
        let big = json!({"a/b": "x".repeat(MAX_METADATA_BYTES)});
        assert_eq!(
            pointers(create(new(json!({"metadata": big})))),
            ["/metadata"]
        );
        let long_key = json!({"a/~".repeat(100): "x"});
        assert_eq!(
            pointers(create(new(json!({"metadata": long_key})))),
            [format!("/metadata/{}", "a~1~0".repeat(100))]
        );
    }

    #[test]
    fn metadata_values_are_strings() {
        let r = serde_json::from_value::<NewChallenge>(new(json!({"metadata": {"a": 1}})));
        assert!(r.is_err());
    }

    #[test]
    fn rejects_unknown_and_dropped_fields() {
        for field in ["keywords", "blurb", "default_priority", "instructions"] {
            let body = new(json!({field: "x"}));
            let err = serde_json::from_value::<NewChallenge>(body.clone())
                .err()
                .unwrap_or_else(|| panic!("{field} accepted"));
            assert!(err.to_string().contains(field), "{err}");
            assert!(serde_json::from_value::<ChallengePatch>(json!({field: "x"})).is_err());
        }
        // new challenges are always unlisted, and start unpaused and unarchived
        for field in ["visibility", "paused", "archived"] {
            let r = serde_json::from_value::<NewChallenge>(new(json!({field: "public"})));
            assert!(r.is_err(), "{field} accepted");
        }
    }

    #[test]
    fn empty_patch_changes_nothing() {
        let c = change(json!({})).unwrap();
        assert_eq!(c.settings, SettingsChange::default());
        assert_eq!(c.lifecycle, LifecycleChange::default());
    }

    #[test]
    fn patch_distinguishes_absent_null_and_value() {
        let c = change(json!({
            "name": " Fix websites ",
            "instruction": "Check it",
            "difficulty": "expert",
            "changeset_source": null,
            "info_url": "",
            "metadata": {"a": "1", "b": null},
            "paused": true,
        }))
        .unwrap();
        assert_eq!(
            c.lifecycle,
            LifecycleChange {
                paused: Some(true),
                ..LifecycleChange::default()
            }
        );
        assert_eq!(
            c.settings,
            SettingsChange {
                name: Some("Fix websites".into()),
                instruction: Some("Check it".into()),
                difficulty: Some(Difficulty::Expert),
                changeset_source: Some(None),
                info_url: Some(None),
                metadata: [("a".into(), Some("1".into())), ("b".into(), None)].into(),
                ..SettingsChange::default()
            }
        );
    }

    #[test]
    fn patch_cant_clear_required_settings() {
        let nulls = json!({
            "name": null, "description": null, "instruction": null, "difficulty": null,
            "changeset_comment": null, "metadata": null, "visibility": null, "paused": null,
            "archived": null,
        });
        assert_eq!(
            pointers(change(nulls)),
            [
                "/name",
                "/description",
                "/instruction",
                "/difficulty",
                "/changeset_comment",
                "/metadata",
                "/visibility",
                "/paused",
                "/archived"
            ]
        );
        let blanks = json!({"description": "", "instruction": " ", "changeset_comment": ""});
        assert_eq!(
            pointers(change(blanks)),
            ["/description", "/instruction", "/changeset_comment"]
        );
    }

    #[test]
    fn patch_validates_values() {
        assert_eq!(
            pointers(change(json!({
                "name": "ab", "imagery": "https://example.com/x.png", "metadata": {"": null},
            }))),
            ["/name", "/imagery", "/metadata/"]
        );
    }
}
