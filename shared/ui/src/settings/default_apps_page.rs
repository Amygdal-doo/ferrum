//! Settings › Default Apps: the files and links this app opens and making
//! it the default for them (see [`crate::default_apps`]), and the terminal
//! and editor Ferrum's own buttons use. Every app has the page; the first
//! part only shows in apps that open something.

use gpui::{AnyElement, App, Hsla, IntoElement, ParentElement, Styled, Window};

use super::{SettingsPage, tint};
use crate::app_info::app_info;
use crate::components::IconName;

pub(super) struct DefaultAppsPage;

impl SettingsPage for DefaultAppsPage {
    fn id(&self) -> &'static str {
        "default-apps"
    }
    fn title(&self) -> &'static str {
        "Default Apps"
    }
    fn icon(&self) -> IconName {
        IconName::Star
    }
    fn tint(&self) -> Hsla {
        tint(0x3f9d63)
    }
    fn keywords(&self) -> &'static [&'static str] {
        &[
            "default",
            "open with",
            "file types",
            "associations",
            "finder",
            "terminal",
            "editor",
            "ssh",
        ]
    }

    fn render(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        let info = app_info(cx);
        let mut page = gpui::div().flex().flex_col().gap_6();
        if let Some(app) = ferrum_defaults::for_binary(info.binary) {
            page = page.children(crate::default_apps::app_sections(app, cx));
        }
        page.child(crate::default_apps::preferences_section(window, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use ferrum_defaults::mock::MockHandlers;
    use ferrum_defaults::{Platform, Target};
    use gpui::{Render, TestAppContext};

    use super::*;
    use crate::app_info::{AppInfo, AppInfoGlobal};

    struct PageView;

    impl Render for PageView {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            DefaultAppsPage.render(window, cx)
        }
    }

    /// The page renders against a mock (never the real LaunchServices),
    /// and its actions change the mock's defaults and the temporary store.
    #[gpui::test]
    fn renders_and_makes_the_app_the_default(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tmp");
        let store = dir.path().join("default-apps.json");
        let markdown = Target::ContentType("net.daringfireball.markdown".into());
        let mock = Rc::new(
            MockHandlers::new(Platform::MacOs).with(markdown.clone(), "com.apple.TextEdit"),
        );
        let handlers: Rc<dyn ferrum_defaults::Handlers> = mock.clone();
        cx.update(|cx| {
            crate::init_for_tests(cx);
            cx.set_global(AppInfoGlobal(Rc::new(AppInfo::new(
                "FerrumIDE",
                "ferrumeditor",
            ))));
            crate::default_apps::set_env(handlers, store.clone(), cx);
        });
        let (_view, cx) = cx.add_window_view(|_, _| PageView);
        cx.run_until_parked();
        let app = ferrum_defaults::for_app("editor").expect("editor");
        cx.update(|_, cx| {
            crate::default_apps::make_default(app, Some(&["markdown"]), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            mock.default_for(&markdown).as_deref(),
            Some("dev.ferrum.editor")
        );
        assert!(ferrum_defaults::ops::can_restore(app, &store));
        cx.update(|_, cx| {
            crate::default_apps::restore(app, cx);
        });
        assert_eq!(
            mock.default_for(&markdown).as_deref(),
            Some("com.apple.TextEdit")
        );
    }

    /// An app that opens nothing still gets the terminal / editor choice.
    #[gpui::test]
    fn renders_for_an_app_without_associations(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tmp");
        let mock: Rc<dyn ferrum_defaults::Handlers> = Rc::new(MockHandlers::new(Platform::Linux));
        cx.update(|cx| {
            crate::init_for_tests(cx);
            cx.set_global(AppInfoGlobal(Rc::new(AppInfo::new(
                "FerrumKit",
                "ferrumkit",
            ))));
            crate::default_apps::set_env(mock, dir.path().join("d.json"), cx);
        });
        let (_view, cx) = cx.add_window_view(|_, _| PageView);
        cx.run_until_parked();
    }
}
