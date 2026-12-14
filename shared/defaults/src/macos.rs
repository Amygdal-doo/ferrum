//! LaunchServices through NSWorkspace (macOS 12+): reading and setting the
//! default app for a content type or URL scheme. The older
//! `LSSetDefaultRoleHandlerForContentType` family is only reachable through
//! `unsafe` FFI, which this workspace forbids; on macOS 11 and earlier the
//! page says to use Finder's Get Info › Open with › Change All instead.
//! macOS may ask the user to confirm a change (URL schemes): that is the
//! user's yes.

use objc2::rc::Retained;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{
    NSBundle, NSError, NSOperatingSystemVersion, NSProcessInfo, NSString, NSURL,
};
use objc2_uniform_type_identifiers::UTType;

use crate::handlers::{HandlerApp, Handlers, Platform, SetOutcome, Target};

pub struct MacHandlers;

fn at_least(major: isize) -> bool {
    NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
        majorVersion: major,
        minorVersion: 0,
        patchVersion: 0,
    })
}

fn content_type(uti: &str) -> Option<Retained<UTType>> {
    at_least(11)
        .then(|| UTType::typeWithIdentifier(&NSString::from_str(uti)))
        .flatten()
}

/// The `.app` URL of the app with bundle id `id`.
fn app_url(id: &str) -> Option<Retained<NSURL>> {
    NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str(id))
}

fn handler_at(url: &NSURL) -> Option<HandlerApp> {
    let bundle = NSBundle::bundleWithURL(url)?;
    let id = bundle.bundleIdentifier()?.to_string();
    let name = url
        .path()
        .map(|p| p.to_string())
        .and_then(|p| {
            std::path::Path::new(&p)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| id.clone());
    Some(HandlerApp { id, name })
}

impl Handlers for MacHandlers {
    fn platform(&self) -> Platform {
        Platform::MacOs
    }

    fn resolve_extension(&self, ext: &str) -> Option<String> {
        if !at_least(11) {
            return None;
        }
        let ty = UTType::typeWithFilenameExtension(&NSString::from_str(ext))?;
        Some(ty.identifier().to_string())
    }

    fn current(&self, target: &Target) -> Option<HandlerApp> {
        if !at_least(12) {
            return None;
        }
        let workspace = NSWorkspace::sharedWorkspace();
        let url = match target {
            Target::ContentType(uti) => {
                let ty = content_type(uti)?;
                workspace.URLForApplicationToOpenContentType(&ty)?
            }
            Target::Scheme(scheme) => {
                let probe = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://")))?;
                workspace.URLForApplicationToOpenURL(&probe)?
            }
            Target::Terminal => return None,
        };
        handler_at(&url)
    }

    fn set(&self, target: &Target, handler: &str) -> Result<SetOutcome, String> {
        if !at_least(12) {
            return Err(
                "needs macOS 12 or later; use Finder's Get Info › Open with › Change All".into(),
            );
        }
        let app = app_url(handler).ok_or_else(|| format!("{handler} is not installed"))?;
        let label = target.label();
        let done = block2::RcBlock::new(move |error: *mut NSError| {
            if !error.is_null() {
                eprintln!("ferrum: macOS did not change the default for {label}");
            }
        });
        let workspace = NSWorkspace::sharedWorkspace();
        match target {
            Target::ContentType(uti) => {
                let ty = content_type(uti).ok_or_else(|| format!("unknown type {uti}"))?;
                workspace.setDefaultApplicationAtURL_toOpenContentType_completionHandler(
                    &app,
                    &ty,
                    Some(&done),
                );
            }
            Target::Scheme(scheme) => {
                workspace.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
                    &app,
                    &NSString::from_str(scheme),
                    Some(&done),
                );
            }
            Target::Terminal => return Err("not a macOS setting".into()),
        }
        Ok(SetOutcome::Requested)
    }

    fn app_name(&self, handler: &str) -> Option<String> {
        app_url(handler)
            .and_then(|url| handler_at(&url))
            .map(|h| h.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read-only: never sets anything.
    #[test]
    fn reads_types_and_defaults_without_changing_them() {
        let handlers = MacHandlers;
        assert_eq!(
            handlers.resolve_extension("txt").as_deref(),
            Some("public.plain-text")
        );
        // Every Mac has a default for plain text (TextEdit at least).
        let current = handlers.current(&Target::ContentType("public.plain-text".into()));
        assert!(current.is_some_and(|h| !h.id.is_empty() && !h.name.is_empty()));
    }
}
