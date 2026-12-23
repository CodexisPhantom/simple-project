//! UI page model: resource names, origins, descriptors and page state.

use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Returns `true` when `name` is a valid resource name for a UI page origin:
/// 1 to 63 bytes of `[a-z0-9-]`, no leading or trailing `-`, and not the
/// reserved `app` label.
///
/// This is the same rule M7-004 enforces at pack time when a resource declares
/// `ui_page`.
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
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Identifies one UI page in the backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PageId(u32);

impl PageId {
    /// The host page of the backend, which holds those of the resources (ui.md §2). Theirs count from
    /// 1.
    pub const HOST: Self = Self(0);

    /// Creates a page id.
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Returns the raw id value.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for PageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<u32> for PageId {
    fn from(id: u32) -> Self {
        Self(id)
    }
}

impl From<PageId> for u32 {
    fn from(page: PageId) -> Self {
        page.0
    }
}

/// A validated page-to-host callback name (`[A-Za-z0-9_.-]{1,64}`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallbackName(String);

impl CallbackName {
    /// Creates a validated callback name.
    pub fn new(name: impl Into<String>) -> Result<Self> {
        let name = name.into();
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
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

impl AsRef<str> for CallbackName {
    fn as_ref(&self) -> &str {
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
        let name = String::deserialize(deserializer)?;
        Self::new(name).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<String> for CallbackName {
    type Error = Error;

    fn try_from(value: String) -> Result<Self> {
        Self::new(value)
    }
}

impl TryFrom<&str> for CallbackName {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self> {
        Self::new(value)
    }
}

/// The origin URL of a UI page: `https://<resource>.sixm`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Origin(String);

impl Origin {
    /// Builds the origin for a validated resource name.
    pub fn for_resource(resource: &str) -> Result<Self> {
        if !is_valid_resource_name(resource) {
            return Err(Error::InvalidResourceName(resource.to_owned()));
        }
        Ok(Self(format!("https://{resource}.sixm")))
    }

    /// Returns the full origin URL.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the host part, for example `hud.sixm`.
    pub fn host(&self) -> &str {
        self.0.strip_prefix("https://").unwrap_or(&self.0)
    }

    /// Returns the resource part, for example `hud`.
    pub fn resource(&self) -> &str {
        self.host()
            .strip_suffix(".sixm")
            .unwrap_or_else(|| self.host())
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn deserialize_resource_name<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let resource = String::deserialize(deserializer)?;
    if !is_valid_resource_name(&resource) {
        return Err(serde::de::Error::custom(Error::InvalidResourceName(
            resource,
        )));
    }
    Ok(resource)
}

/// What a resource manifest declares for its UI page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageDescriptor {
    /// Owning resource name; must satisfy [`is_valid_resource_name`].
    #[serde(deserialize_with = "deserialize_resource_name")]
    pub resource: String,
    /// Page path inside the resource package, for example `html/index.html`.
    pub page: String,
    /// Files the request handler may serve for this page.
    pub files: Vec<String>,
    /// Callback names declared by the resource.
    pub callbacks: Vec<CallbackName>,
    /// Whether developer mode (no-store caching, hot reload) applies.
    pub dev: bool,
}

impl PageDescriptor {
    /// Creates a descriptor after validating its resource name.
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

    /// Validates the descriptor's resource name.
    pub fn validate(&self) -> Result<()> {
        if !is_valid_resource_name(&self.resource) {
            return Err(Error::InvalidResourceName(self.resource.clone()));
        }
        Ok(())
    }

    /// Returns the origin URL this descriptor's page is loaded from.
    pub fn origin(&self) -> Result<Origin> {
        Origin::for_resource(&self.resource)
    }
}

/// Whether a page is currently shown.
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
    /// No backend page exists yet.
    #[default]
    NotMaterialized,
    /// The backend page is materialized.
    Materialized,
    /// Materialization failed and the page is unavailable.
    Failed,
}

/// A UI page: identity, descriptor, origin and runtime visibility and
/// materialization state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiPage {
    id: PageId,
    descriptor: PageDescriptor,
    origin: Origin,
    visibility: Visibility,
    materialization: Materialization,
}

impl UiPage {
    /// Creates a page from a descriptor, deriving its origin.
    pub fn new(id: PageId, descriptor: PageDescriptor) -> Result<Self> {
        let origin = Origin::for_resource(&descriptor.resource)?;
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

    /// Returns the current visibility state.
    pub fn visibility(&self) -> Visibility {
        self.visibility
    }

    /// Returns the current materialization state.
    pub fn materialization(&self) -> Materialization {
        self.materialization
    }

    /// Returns `true` while the page is visible.
    pub fn is_visible(&self) -> bool {
        self.visibility == Visibility::Visible
    }

    /// Returns `true` while the page is materialized.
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
    use super::{
        CallbackName, Materialization, Origin, PageDescriptor, PageId, UiPage, Visibility,
        is_valid_resource_name,
    };

    #[test]
    fn valid_resource_names_are_accepted() {
        let longest = "a".repeat(63);
        for name in ["hud", "my-resource", "a", "a1", "0-foo", longest.as_str()] {
            assert!(is_valid_resource_name(name), "{name}");
            assert!(Origin::for_resource(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn origin_maps_resource_names_to_sixm_hosts() {
        assert_eq!(
            Origin::for_resource("hud").unwrap().as_str(),
            "https://hud.sixm"
        );
        assert_eq!(
            Origin::for_resource("my-resource").unwrap().as_str(),
            "https://my-resource.sixm"
        );
        let origin = Origin::for_resource("hud").unwrap();
        assert_eq!(origin.host(), "hud.sixm");
        assert_eq!(origin.resource(), "hud");
    }

    #[test]
    fn invalid_resource_names_are_rejected() {
        let long64 = "a".repeat(64);
        for name in [
            "",
            "app",
            "-hud",
            "hud-",
            "Hud",
            "hud_ui",
            "hud!",
            "hu d",
            "hüd",
            long64.as_str(),
        ] {
            assert!(!is_valid_resource_name(name), "{name}");
            assert!(Origin::for_resource(name).is_err(), "{name}");
        }
    }

    #[test]
    fn callback_names_follow_the_wire_pattern() {
        for name in ["close", "a.b-c_d", "0", &"a".repeat(64)] {
            assert!(CallbackName::new(name).is_ok(), "{name}");
        }
        let long65 = "a".repeat(65);
        for name in ["", "bad name", "a/b", "é", long65.as_str()] {
            assert!(CallbackName::new(name).is_err(), "{name}");
        }
    }

    #[test]
    fn page_descriptor_round_trips_through_serde() {
        let descriptor = PageDescriptor::new(
            "hud",
            "html/index.html",
            vec!["html/index.html".to_owned(), "style.css".to_owned()],
            vec![CallbackName::new("close").unwrap()],
            false,
        )
        .unwrap();
        let json = serde_json::to_string(&descriptor).unwrap();
        let decoded: PageDescriptor = serde_json::from_str(&json).unwrap();
        assert_eq!(descriptor, decoded);
    }

    #[test]
    fn page_descriptor_deserialize_rejects_invalid_resource_names() {
        let long64 = "a".repeat(64);
        for resource in ["", "app", "-hud", "hud-", "Hud", "hud_ui", long64.as_str()] {
            let json = serde_json::json!({
                "resource": resource,
                "page": "html/index.html",
                "files": [],
                "callbacks": [],
                "dev": false,
            });
            assert!(
                serde_json::from_value::<PageDescriptor>(json).is_err(),
                "{resource}"
            );
        }
    }

    #[test]
    fn page_descriptor_construction_and_validation_reject_invalid_names() {
        assert!(PageDescriptor::new("Hud", "index.html", Vec::new(), Vec::new(), false).is_err());
        let manual = PageDescriptor {
            resource: "hud_ui".to_owned(),
            page: "index.html".to_owned(),
            files: Vec::new(),
            callbacks: Vec::new(),
            dev: false,
        };
        assert!(manual.validate().is_err());
        assert!(manual.origin().is_err());
    }

    #[test]
    fn page_descriptor_deserialize_validates_callback_names() {
        let json = serde_json::json!({
            "resource": "hud",
            "page": "index.html",
            "files": [],
            "callbacks": ["bad name"],
            "dev": false,
        });
        assert!(serde_json::from_value::<PageDescriptor>(json).is_err());
    }

    #[test]
    fn ui_page_starts_hidden_and_unmaterialized() {
        let descriptor =
            PageDescriptor::new("hud", "html/index.html", Vec::new(), Vec::new(), false).unwrap();
        let mut page = UiPage::new(PageId::new(7), descriptor).unwrap();
        assert_eq!(page.id(), PageId::new(7));
        assert_eq!(page.resource(), "hud");
        assert_eq!(page.origin().as_str(), "https://hud.sixm");
        assert_eq!(page.visibility(), Visibility::Hidden);
        assert_eq!(page.materialization(), Materialization::NotMaterialized);
        assert!(!page.is_visible());
        assert!(!page.is_materialized());

        page.set_visible(true);
        page.set_materialization(Materialization::Materialized);
        assert!(page.is_visible());
        assert!(page.is_materialized());

        page.set_visibility(Visibility::Hidden);
        page.set_materialization(Materialization::Failed);
        assert!(!page.is_visible());
        assert!(!page.is_materialized());
    }

    #[test]
    fn ui_page_new_rejects_an_invalid_descriptor_resource() {
        let descriptor = PageDescriptor {
            resource: "Hud".to_owned(),
            page: "index.html".to_owned(),
            files: Vec::new(),
            callbacks: Vec::new(),
            dev: false,
        };
        assert!(UiPage::new(PageId::new(1), descriptor).is_err());
    }
}
