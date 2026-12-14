//! An in-memory [`Handlers`] for tests (this crate's, the Settings page's
//! and the launcher's): nothing touches the real system.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::handlers::{HandlerApp, Handlers, Platform, SetOutcome, Target};

pub struct MockHandlers {
    pub platform: Platform,
    /// Target → handler id.
    pub defaults: RefCell<HashMap<Target, String>>,
    /// Extension → UTI, as macOS would resolve it.
    pub extensions: HashMap<String, String>,
    /// Every `set` call, in order.
    pub calls: RefCell<Vec<(Target, String)>>,
}

impl MockHandlers {
    #[must_use]
    pub fn new(platform: Platform) -> Self {
        Self {
            platform,
            defaults: RefCell::default(),
            extensions: HashMap::new(),
            calls: RefCell::default(),
        }
    }

    /// Sets a default as if the user had chosen it elsewhere.
    pub fn with(self, target: Target, handler: &str) -> Self {
        self.defaults
            .borrow_mut()
            .insert(target, handler.to_owned());
        self
    }

    #[must_use]
    pub fn default_for(&self, target: &Target) -> Option<String> {
        self.defaults.borrow().get(target).cloned()
    }
}

/// `com.apple.TextEdit` → `TextEdit`.
fn name_of(id: &str) -> String {
    id.rsplit('.').next().unwrap_or(id).to_owned()
}

impl Handlers for MockHandlers {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn resolve_extension(&self, ext: &str) -> Option<String> {
        self.extensions.get(ext).cloned()
    }

    fn current(&self, target: &Target) -> Option<HandlerApp> {
        let id = self.default_for(target)?;
        Some(HandlerApp {
            name: name_of(&id),
            id,
        })
    }

    fn set(&self, target: &Target, handler: &str) -> Result<SetOutcome, String> {
        self.calls
            .borrow_mut()
            .push((target.clone(), handler.to_owned()));
        if self.platform == Platform::Windows {
            return Ok(SetOutcome::OpenedSettings);
        }
        self.defaults
            .borrow_mut()
            .insert(target.clone(), handler.to_owned());
        Ok(SetOutcome::Requested)
    }

    fn app_name(&self, handler: &str) -> Option<String> {
        Some(name_of(handler))
    }
}
