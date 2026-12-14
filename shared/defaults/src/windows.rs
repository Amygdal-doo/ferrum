//! Windows forbids apps from setting defaults (the user picks them in
//! Settings › Apps › Default apps, where the installer's Capabilities
//! list the app). "Make default" opens that page.

use crate::handlers::{HandlerApp, Handlers, Platform, SetOutcome, Target};

pub struct WindowsHandlers;

impl Handlers for WindowsHandlers {
    fn platform(&self) -> Platform {
        Platform::Windows
    }

    fn resolve_extension(&self, _ext: &str) -> Option<String> {
        None
    }

    fn current(&self, _target: &Target) -> Option<HandlerApp> {
        None
    }

    fn set(&self, _target: &Target, _handler: &str) -> Result<SetOutcome, String> {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", "ms-settings:defaultapps"])
            .spawn()
            .map(|_| SetOutcome::OpenedSettings)
            .map_err(|e| format!("could not open Settings: {e}"))
    }

    fn app_name(&self, _handler: &str) -> Option<String> {
        None
    }
}
