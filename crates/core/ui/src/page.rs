//! Page model: resource names, pages, origins and callbacks.

use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Returns `true` when `name` is a valid resource name: 1-63 bytes of
/// `[a-z0-9-]`, no leading or trailing `-`, and not `"app"`.
pub fn is_valid_resource_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 63 || name == "app" {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Identifies a UI page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PageId(pub u32);

impl PageId {
    /// Creates a new page id.
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Returns the raw id value.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// A validated page-to-host callback name (`[A-Za-z0-9_.-]{1,64}`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CallbackName(String);

impl CallbackName {
    /// Creates a validated callback name.
    pub fn new(name: impl Into<String>) -> Result<Self> {
        let name = name.into();
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
        {
            return Err(Error::InvalidCallbackName(name));
        }
        Ok(Self(name))
    }

    /// Returns the callback name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CallbackName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Deref for CallbackName {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Serialize for CallbackName {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CallbackName {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::new(s).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<String> for CallbackName {
    type Error = crate::Error;

    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl TryFrom<&str> for CallbackName {
    type Error = crate::Error;

    fn try_from(value: &str) -> Result<Self> {
        Self::new(value)
    }
}

/// The origin URL of a page (`https://<resource>.sixm`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin(String);

impl Origin {
    /// Builds the origin for `resource`.
    pub fn for_resource(resource: &str) -> Result<Self> {
        if !is_valid_resource_name(resource) {
            return Err(Error::InvalidResourceName(resource.to_owned()));
        }
        Ok(Self(format!("https://{resource}.sixm")))
    }

    /// Returns the resource part of this origin.
    pub fn resource(&self) -> &str {
        self.host()
            .strip_suffix(".sixm")
            .unwrap_or_else(|| self.host())
    }

    /// Returns the host part (e.g. `"hud.sixm"`).
    pub fn host(&self) -> &str {
        self.0.strip_prefix("https://").unwrap_or(&self.0)
    }

    /// Returns the full origin URL.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn deserialize_resource<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    let s = String::deserialize(deserializer)?;
    if !is_valid_resource_name(&s) {
        return Err(serde::de::Error::custom(format!(
            "invalid resource name `{s}`"
        )));
    }
    Ok(s)
}

/// Static description of a UI page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageDescriptor {
    /// Owning resource name.
    #[serde(deserialize_with = "deserialize_resource")]
    pub resource: String,
    /// Page path within the resource.
    pub page: String,
    /// Files served for this page.
    pub files: Vec<String>,
    /// Callbacks this page may invoke.
    pub callbacks: Vec<CallbackName>,
    /// Whether developer tools apply to this page.
    pub dev: bool,
}

impl PageDescriptor {
    /// Creates a validated page descriptor.
    pub fn new(
        resource: impl Into<String>,
        page: impl Into<String>,
        files: Vec<String>,
        callbacks: Vec<CallbackName>,
        dev: bool,
    ) -> Result<Self> {
        let descriptor = Self {
            resource: resource.into(),
            page: page.into(),
            files,
            callbacks,
            dev,
        };
        descriptor.validate()?;
        Ok(descriptor)
    }

    /// Validates this descriptor's resource name.
    pub fn validate(&self) -> Result<()> {
        if !is_valid_resource_name(&self.resource) {
            return Err(Error::InvalidResourceName(self.resource.clone()));
        }
        Ok(())
    }

    /// Returns the origin URL for this descriptor's resource.
    pub fn origin(&self) -> Result<Origin> {
        Origin::for_resource(&self.resource)
    }
}

/// Whether a page is currently visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Visibility {
    /// The page is hidden.
    #[default]
    Hidden,
    /// The page is visible.
    Visible,
}

/// Whether a page has been materialized in the backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Materialization {
    /// The page has not been materialized yet.
    #[default]
    NotMaterialized,
    /// The page is materialized.
    Materialized,
    /// Materialization failed.
    Failed,
}

/// A live UI page: id, descriptor, origin and runtime state.
#[derive(Clone, Debug, PartialEq)]
pub struct UiPage {
    id: PageId,
    descriptor: PageDescriptor,
    origin: Origin,
    visibility: Visibility,
    materialization: Materialization,
}

impl UiPage {
    /// Creates a page, deriving the origin from the descriptor's resource.
    pub fn new(id: PageId, descriptor: PageDescriptor) -> Result<Self> {
        let origin = descriptor.origin()?;
        Ok(Self {
            id,
            descriptor,
            origin,
            visibility: Visibility::Hidden,
            materialization: Materialization::NotMaterialized,
        })
    }

    /// Returns the page id.
    pub fn id(&self) -> PageId {
        self.id
    }

    /// Returns the page descriptor.
    pub fn descriptor(&self) -> &PageDescriptor {
        &self.descriptor
    }

    /// Returns the page origin.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// Returns the owning resource name.
    pub fn resource(&self) -> &str {
        &self.descriptor.resource
    }

    /// Returns the visibility state.
    pub fn visibility(&self) -> Visibility {
        self.visibility
    }

    /// Returns the materialization state.
    pub fn materialization(&self) -> Materialization {
        self.materialization
    }

    /// Returns `true` when the page is visible.
    pub fn is_visible(&self) -> bool {
        self.visibility == Visibility::Visible
    }

    /// Returns `true` when the page is materialized.
    pub fn is_materialized(&self) -> bool {
        self.materialization == Materialization::Materialized
    }

    /// Sets the visibility state.
    pub fn set_visibility(&mut self, visibility: Visibility) {
        self.visibility = visibility;
    }

    /// Sets visibility from a boolean.
    pub fn set_visible(&mut self, visible: bool) {
        self.visibility = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }

    /// Sets the materialization state.
    pub fn set_materialization(&mut self, materialization: Materialization) {
        self.materialization = materialization;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_resource_names_accepted() {
        for name in ["hud", "my-resource", "a", "a1", &"a".repeat(63)] {
            assert!(is_valid_resource_name(name), "{name}");
            assert!(Origin::for_resource(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn invalid_resource_names_rejected() {
        let long64 = "a".repeat(64);
        let cases = [
            "",
            "app",
            "-hud",
            "hud-",
            "Hud",
            "hud_ui",
            "hud!",
            "hu d",
            long64.as_str(),
        ];
        for name in cases {
            assert!(!is_valid_resource_name(name), "{name}");
            assert!(Origin::for_resource(name).is_err(), "{name}");
        }
    }

    #[test]
    fn descriptor_round_trips_through_serde() {
        let d = PageDescriptor::new(
            "hud",
            "html/index.html",
            vec!["html/index.html".to_owned()],
            vec![CallbackName::new("close").unwrap()],
            false,
        )
        .unwrap();
        let json = serde_json::to_string(&d).unwrap();
        let back: PageDescriptor = serde_json::from_str(&json).unwrap();
        assert_eq!(d, back);
    }

    #[test]
    fn descriptor_deserialize_rejects_invalid_resource() {
        let long64 = format!(r#""{}""#, "a".repeat(64));
        for resource in [
            r#""Hud""#,
            r#""app""#,
            r#""-hud""#,
            r#""hud-""#,
            long64.as_str(),
        ] {
            let json = format!(
                r#"{{"resource":{resource},"page":"p","files":[],"callbacks":[],"dev":false}}"#
            );
            assert!(serde_json::from_str::<PageDescriptor>(&json).is_err());
        }
    }

    #[test]
    fn descriptor_new_and_validate_reject_invalid() {
        let bad = PageDescriptor {
            resource: "Hud".to_owned(),
            page: "p".to_owned(),
            files: vec![],
            callbacks: vec![],
            dev: false,
        };
        assert!(bad.validate().is_err());
        assert!(PageDescriptor::new("Hud", "p", vec![], vec![], false).is_err());
    }

    #[test]
    fn callback_name_validation() {
        for name in ["close", "a.b-c_d"] {
            assert!(CallbackName::new(name).is_ok(), "{name}");
        }
        let long65 = "a".repeat(65);
        for name in ["", "bad name", "a/b", long65.as_str()] {
            assert!(CallbackName::new(name).is_err(), "{name}");
        }
    }
}
